#!/usr/bin/env bash
set -euo pipefail

# Lecturise one-line Linux installer
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash -s -- --cpu
#   curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash -s -- --uninstall

MIN_RUST_MAJOR=1
MIN_RUST_MINOR=85

MODE="install"
CPU_ONLY=0
GIT_REF="main"
REF_EXPLICIT=0
REPO_URL="${LECTURISE_REPO_URL:-https://github.com/Dan-Banfield/Lecturise.git}"
PREFIX="${LECTURISE_PREFIX:-/usr/local}"
TMP_DIR=""

if [[ -t 1 ]]; then
    C_BLUE=$'\033[1;34m'
    C_GREEN=$'\033[1;32m'
    C_YELLOW=$'\033[1;33m'
    C_RED=$'\033[1;31m'
    C_RESET=$'\033[0m'
else
    C_BLUE=""
    C_GREEN=""
    C_YELLOW=""
    C_RED=""
    C_RESET=""
fi

info() { printf '%s==>%s %s\n' "${C_BLUE}" "${C_RESET}" "$*"; }
ok()   { printf '%s==>%s %s\n' "${C_GREEN}" "${C_RESET}" "$*"; }
warn() { printf '%sWarning:%s %s\n' "${C_YELLOW}" "${C_RESET}" "$*" >&2; }
err()  { printf '%sError:%s %s\n' "${C_RED}" "${C_RESET}" "$*" >&2; }

usage() {
    cat <<'EOF'
Usage: install.sh [OPTIONS]

Install or uninstall Lecturise on Linux using your system package manager.

Options:
  --cpu             Build CPU-only Whisper transcription (skip Vulkan packages)
  --ref <ref>       Git branch, tag, or commit to build (default: main)
  --uninstall       Remove Lecturise binary, desktop entry, and icon
  -h, --help        Show this help message and exit

Environment variables:
  LECTURISE_PREFIX    Install prefix (default: /usr/local)
  LECTURISE_REPO_URL  Git repository URL to clone
EOF
}

parse_args() {
    MODE="install"
    CPU_ONLY=0
    GIT_REF="main"
    REF_EXPLICIT=0
    REPO_URL="${LECTURISE_REPO_URL:-https://github.com/Dan-Banfield/Lecturise.git}"
    PREFIX="${LECTURISE_PREFIX:-/usr/local}"

    while [[ $# -gt 0 ]]; do
        case "$1" in
            --cpu)
                CPU_ONLY=1
                shift
                ;;
            --uninstall)
                MODE="uninstall"
                shift
                ;;
            --ref)
                if [[ $# -lt 2 || -z "${2}" ]]; then
                    err "--ref requires a branch, tag, or commit argument."
                    return 1
                fi
                GIT_REF="$2"
                REF_EXPLICIT=1
                shift 2
                ;;
            --ref=*)
                GIT_REF="${1#--ref=}"
                if [[ -z "${GIT_REF}" ]]; then
                    err "--ref requires a non-empty value."
                    return 1
                fi
                REF_EXPLICIT=1
                shift
                ;;
            -h|--help)
                usage
                exit 0
                ;;
            *)
                err "Unknown option: $1 (run with --help for usage)"
                return 1
                ;;
        esac
    done
}

check_environment() {
    local os="${UNAME_OVERRIDE:-$(uname -s)}"
    if [[ "${os}" != "Linux" ]]; then
        err "Lecturise's install.sh supports Linux only (detected: ${os})."
        return 1
    fi

    local eff_uid="${EUID_OVERRIDE:-${EUID}}"
    if [[ "${eff_uid}" -eq 0 && -n "${SUDO_USER:-}" ]]; then
        err "Please run this installer without sudo (it will prompt for sudo automatically when installing system packages)."
        return 1
    fi
}

run_root() {
    local eff_uid="${EUID_OVERRIDE:-${EUID}}"
    if [[ "${eff_uid}" -eq 0 ]]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        err "sudo is required to run: $*"
        return 1
    fi
}

prefix_is_writable() {
    local dir="${PREFIX}"
    while [[ ! -e "${dir}" && "${dir}" != "/" && "${dir}" != "." ]]; do
        dir="$(dirname "${dir}")"
    done
    [[ -d "${dir}" && -w "${dir}" ]]
}

run_prefix_cmd() {
    if prefix_is_writable; then
        "$@"
    else
        run_root "$@"
    fi
}

detect_pkg_manager() {
    if command -v pacman >/dev/null 2>&1; then
        echo "pacman"
    elif command -v apt-get >/dev/null 2>&1; then
        echo "apt"
    elif command -v dnf >/dev/null 2>&1; then
        echo "dnf"
    elif command -v zypper >/dev/null 2>&1; then
        echo "zypper"
    else
        err "No supported package manager found (expected pacman, apt-get, dnf, or zypper)."
        err "Install manually: git, curl, cmake, clang, pkg-config, GTK3, WebKit2GTK 4.1, libxdo/xdotool, ffmpeg, and (optional GPU) Vulkan headers/loader/shaderc."
        return 1
    fi
}

core_packages() {
    local pm="$1"
    case "${pm}" in
        pacman)
            echo "git curl base-devel pkgconf cmake clang webkit2gtk-4.1 gtk3 xdotool ffmpeg"
            ;;
        apt)
            echo "git curl build-essential pkg-config cmake clang libclang-dev libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev libssl-dev ffmpeg"
            ;;
        dnf)
            local pkgs="git curl gcc gcc-c++ make pkgconf-pkg-config cmake clang clang-devel gtk3-devel webkit2gtk4.1-devel libxdo-devel openssl-devel"
            if ! command -v ffmpeg >/dev/null 2>&1; then
                pkgs="${pkgs} ffmpeg-free"
            fi
            echo "${pkgs}"
            ;;
        zypper)
            local pkgs="git curl gcc gcc-c++ make pkg-config cmake clang clang-devel gtk3-devel webkit2gtk3-devel xdotool-devel libopenssl-devel"
            if ! command -v ffmpeg >/dev/null 2>&1; then
                pkgs="${pkgs} ffmpeg"
            fi
            echo "${pkgs}"
            ;;
        *)
            err "Unsupported package manager: ${pm}"
            return 1
            ;;
    esac
}

vulkan_packages() {
    local pm="$1"
    case "${pm}" in
        pacman) echo "vulkan-headers vulkan-icd-loader shaderc" ;;
        apt)    echo "libvulkan-dev glslc" ;;
        dnf)    echo "vulkan-headers vulkan-loader-devel glslc" ;;
        zypper) echo "vulkan-headers vulkan-devel shaderc" ;;
        *)
            err "Unsupported package manager: ${pm}"
            return 1
            ;;
    esac
}

has_glslc() {
    command -v glslc >/dev/null 2>&1
}

install_pkg_list() {
    local pm="$1"
    shift
    case "${pm}" in
        pacman)
            run_root pacman -S --needed --noconfirm "$@"
            ;;
        apt)
            run_root env DEBIAN_FRONTEND=noninteractive apt-get install -y "$@"
            ;;
        dnf)
            run_root dnf install -y "$@"
            ;;
        zypper)
            run_root zypper --non-interactive install --no-recommends "$@"
            ;;
        *)
            err "Unsupported package manager: ${pm}"
            return 1
            ;;
    esac
}

install_system_deps() {
    local pm="$1"
    local core_str
    core_str="$(core_packages "${pm}")"
    # shellcheck disable=SC2206
    local core_arr=( ${core_str} )

    info "Installing system dependencies with ${pm}..."
    if [[ "${pm}" == "apt" ]]; then
        run_root apt-get update -qq
    fi
    install_pkg_list "${pm}" "${core_arr[@]}"

    if [[ "${CPU_ONLY}" -eq 0 ]]; then
        local vk_str
        vk_str="$(vulkan_packages "${pm}")"
        # shellcheck disable=SC2206
        local vk_arr=( ${vk_str} )

        info "Installing Vulkan GPU build dependencies with ${pm}..."
        if ! install_pkg_list "${pm}" "${vk_arr[@]}" || ! has_glslc; then
            warn "Vulkan shader build tools (glslc / Vulkan headers) could not be installed; falling back to CPU-only build (--no-default-features)."
            CPU_ONLY=1
        fi
    fi
}

rustc_meets_minimum() {
    local bin="${1:-rustc}"
    if [[ "${bin}" != */* ]]; then
        command -v "${bin}" >/dev/null 2>&1 || return 1
    elif [[ ! -x "${bin}" ]]; then
        return 1
    fi

    local ver_line
    ver_line="$("${bin}" --version 2>/dev/null || true)"
    if [[ "${ver_line}" =~ ([0-9]+)\.([0-9]+)\.([0-9]+) ]]; then
        local major="${BASH_REMATCH[1]}"
        local minor="${BASH_REMATCH[2]}"
        if (( major > MIN_RUST_MAJOR || (major == MIN_RUST_MAJOR && minor >= MIN_RUST_MINOR) )); then
            return 0
        fi
    fi
    return 1
}

prepend_cargo_bin() {
    local cargo_bin="${CARGO_HOME:-${HOME}/.cargo}/bin"
    if [[ -d "${cargo_bin}" && "${PATH}" != "${cargo_bin}:"* ]]; then
        export PATH="${cargo_bin}:${PATH}"
        hash -r 2>/dev/null || true
    fi
}

rust_ready() {
    command -v cargo >/dev/null 2>&1 || return 1
    if command -v rustup >/dev/null 2>&1; then
        RUSTUP_TOOLCHAIN=stable rustc_meets_minimum
    else
        rustc_meets_minimum
    fi
}

ensure_rust() {
    prepend_cargo_bin

    if rust_ready; then
        if command -v rustup >/dev/null 2>&1; then
            info "Using existing $(RUSTUP_TOOLCHAIN=stable rustc --version)"
        else
            info "Using existing $(rustc --version)"
        fi
        return 0
    fi

    if command -v rustup >/dev/null 2>&1; then
        info "Updating Rust stable toolchain via rustup (Lecturise requires Rust ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR}+)..."
        rustup toolchain install stable --profile minimal < /dev/null
        rustup default stable < /dev/null
    else
        info "Installing Rust stable toolchain via rustup..."
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
            | sh -s -- -y --no-modify-path --default-toolchain stable --profile minimal < /dev/null
    fi

    prepend_cargo_bin
    hash -r 2>/dev/null || true

    if ! rust_ready; then
        err "Rust ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR}+ (stable) and cargo are required, but could not be configured."
        return 1
    fi
    if command -v rustup >/dev/null 2>&1; then
        info "Using $(RUSTUP_TOOLCHAIN=stable rustc --version)"
    else
        info "Using $(rustc --version)"
    fi
}

is_lecturise_repo() {
    local dir="$1"
    [[ -f "${dir}/Cargo.toml" && -f "${dir}/crates/app/Cargo.toml" ]] \
        && grep -q 'name = "lecturise"' "${dir}/crates/app/Cargo.toml"
}

prepare_source() {
    local tmp_dir="$1"

    if [[ "${REF_EXPLICIT}" -eq 0 ]]; then
        if is_lecturise_repo "${PWD}"; then
            echo "${PWD}"
            return 0
        fi
        if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
            local script_dir
            script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
            if is_lecturise_repo "${script_dir}"; then
                echo "${script_dir}"
                return 0
            fi
        fi
    fi

    local clone_dir="${tmp_dir}/src"
    info "Cloning Lecturise (${GIT_REF})..." >&2
    if ! git clone --depth 1 --branch "${GIT_REF}" "${REPO_URL}" "${clone_dir}" >&2 2>/dev/null; then
        rm -rf "${clone_dir}"
        git clone "${REPO_URL}" "${clone_dir}" >&2
        git -C "${clone_dir}" checkout --quiet "${GIT_REF}" >&2
    fi
    echo "${clone_dir}"
}

build_lecturise() {
    local src_dir="$1"
    local target_dir="$2"
    local cargo_args=(build --release -p lecturise)

    if [[ "${CPU_ONLY}" -eq 1 ]]; then
        info "Building Lecturise (CPU-only Whisper transcription)..."
        cargo_args+=(--no-default-features)
    else
        info "Building Lecturise (Vulkan GPU transcription; first build compiles shaders and may take several minutes)..."
    fi

    (
        cd "${src_dir}"
        CARGO_TARGET_DIR="${target_dir}" cargo "${cargo_args[@]}"
    )
}

refresh_desktop_caches() {
    local apps_dir="${PREFIX}/share/applications"
    local hicolor_dir="${PREFIX}/share/icons/hicolor"

    if [[ -d "${apps_dir}" ]] && command -v update-desktop-database >/dev/null 2>&1; then
        run_prefix_cmd update-desktop-database "${apps_dir}" >/dev/null 2>&1 || true
    fi
    if [[ -d "${hicolor_dir}" ]] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
        run_prefix_cmd gtk-update-icon-cache -q -t -f "${hicolor_dir}" >/dev/null 2>&1 || true
    fi
}

install_artifacts() {
    local binary_path="$1"
    local src_dir="$2"
    local bin_dir="${PREFIX}/bin"
    local apps_dir="${PREFIX}/share/applications"
    local icons_dir="${PREFIX}/share/icons/hicolor/scalable/apps"

    info "Installing Lecturise to ${PREFIX}..."
    run_prefix_cmd install -d "${bin_dir}" "${apps_dir}" "${icons_dir}"
    run_prefix_cmd install -m 0755 "${binary_path}" "${bin_dir}/lecturise"

    local rendered_desktop line
    rendered_desktop="$(mktemp)"
    while IFS= read -r line || [[ -n "${line}" ]]; do
        if [[ "${line}" == Exec=* ]]; then
            printf 'Exec=%s/lecturise\n' "${bin_dir}"
        else
            printf '%s\n' "${line}"
        fi
    done < "${src_dir}/assets/lecturise.desktop" > "${rendered_desktop}"
    run_prefix_cmd install -m 0644 "${rendered_desktop}" "${apps_dir}/lecturise.desktop"
    rm -f "${rendered_desktop}"

    run_prefix_cmd install -m 0644 "${src_dir}/assets/lecturise.svg" "${icons_dir}/lecturise.svg"
    refresh_desktop_caches
}

uninstall_lecturise() {
    local bin_path="${PREFIX}/bin/lecturise"
    local desktop_path="${PREFIX}/share/applications/lecturise.desktop"
    local icon_path="${PREFIX}/share/icons/hicolor/scalable/apps/lecturise.svg"

    info "Removing Lecturise from ${PREFIX}..."
    run_prefix_cmd rm -f "${bin_path}" "${desktop_path}" "${icon_path}"
    refresh_desktop_caches

    ok "Lecturise has been uninstalled."
    info "Your lecture library and settings were left untouched (~/Lectures, ~/.config/lecturise, ~/.local/share/lecturise)."
}

check_llm_cli() {
    local found=()
    local cli
    for cli in claude gemini agy; do
        if command -v "${cli}" >/dev/null 2>&1; then
            found+=("${cli}")
        fi
    done

    if [[ ${#found[@]} -gt 0 ]]; then
        info "Detected LLM CLI(s): ${found[*]}."
    else
        warn "No supported LLM CLI (claude, gemini, or agy) was found on PATH."
        printf '    Install and sign in to at least one before generating study documents:\n'
        printf '      - Claude Code CLI (claude)\n'
        printf '      - Gemini CLI (gemini)\n'
        printf '      - Antigravity CLI (agy)\n'
    fi
}

cleanup_tmp() {
    if [[ -n "${TMP_DIR}" && -d "${TMP_DIR}" ]]; then
        rm -rf "${TMP_DIR}"
    fi
}

main() {
    parse_args "$@"
    check_environment

    if [[ "${MODE}" == "uninstall" ]]; then
        uninstall_lecturise
        return 0
    fi

    local pm
    pm="$(detect_pkg_manager)"
    install_system_deps "${pm}"
    ensure_rust

    TMP_DIR="$(mktemp -d)"
    trap cleanup_tmp EXIT

    local src_dir target_dir
    src_dir="$(prepare_source "${TMP_DIR}")"
    target_dir="${TMP_DIR}/target"

    build_lecturise "${src_dir}" "${target_dir}"
    install_artifacts "${target_dir}/release/lecturise" "${src_dir}"

    local mode_label="Vulkan GPU"
    if [[ "${CPU_ONLY}" -eq 1 ]]; then
        mode_label="CPU-only"
    fi
    ok "Lecturise installed to ${PREFIX}/bin/lecturise (${mode_label} Whisper build)."
    info "Launch from your app menu or run: lecturise"
    check_llm_cli
}

if [[ -z "${BASH_SOURCE[0]:-}" || "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
