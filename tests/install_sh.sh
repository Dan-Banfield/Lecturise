#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_SH="${REPO_ROOT}/install.sh"

# Source the installer so every test calls its real functions.
# shellcheck source=../install.sh
source "${INSTALL_SH}"

PASS_COUNT=0
FAIL_COUNT=0
TEST_TMP="$(mktemp -d)"
trap 'rm -rf "${TEST_TMP}"' EXIT

assert_eq() {
    local actual="$1"
    local expected="$2"
    local msg="${3:-assertion failed}"
    if [[ "${actual}" != "${expected}" ]]; then
        printf '  FAIL: %s\n    expected: %q\n    actual:   %q\n' "${msg}" "${expected}" "${actual}" >&2
        return 1
    fi
}

assert_contains() {
    local haystack="$1"
    local needle="$2"
    local msg="${3:-expected substring not found}"
    if [[ "${haystack}" != *"${needle}"* ]]; then
        printf '  FAIL: %s\n    expected to contain: %q\n    actual: %q\n' "${msg}" "${needle}" "${haystack}" >&2
        return 1
    fi
}

assert_not_contains() {
    local haystack="$1"
    local needle="$2"
    local msg="${3:-unexpected substring found}"
    if [[ "${haystack}" == *"${needle}"* ]]; then
        printf '  FAIL: %s\n    expected NOT to contain: %q\n    actual: %q\n' "${msg}" "${needle}" "${haystack}" >&2
        return 1
    fi
}

make_stub() {
    local dir="$1"
    local name="$2"
    local body="${3:-exit 0}"
    mkdir -p "${dir}"
    printf '#!/usr/bin/env bash\n%s\n' "${body}" > "${dir}/${name}"
    chmod +x "${dir}/${name}"
}

run_test() {
    local name="$1"
    local rc=0
    set +e
    ( set -euo pipefail; "${name}" )
    rc=$?
    set -e
    if [[ "${rc}" -eq 0 ]]; then
        printf 'PASS: %s\n' "${name}"
        PASS_COUNT=$((PASS_COUNT + 1))
    else
        printf 'FAIL: %s\n' "${name}" >&2
        FAIL_COUNT=$((FAIL_COUNT + 1))
    fi
}

test_parse_args_defaults_and_flags() {
    unset LECTURISE_PREFIX || true
    parse_args
    assert_eq "${MODE}" "install" "default MODE"
    assert_eq "${CPU_ONLY}" "0" "default CPU_ONLY"
    assert_eq "${GIT_REF}" "main" "default GIT_REF"
    assert_eq "${REF_EXPLICIT}" "0" "default REF_EXPLICIT"
    assert_eq "${PREFIX}" "/usr/local" "default PREFIX"

    parse_args --cpu --ref v1.0.0
    assert_eq "${CPU_ONLY}" "1" "--cpu flag"
    assert_eq "${GIT_REF}" "v1.0.0" "--ref value"
    assert_eq "${REF_EXPLICIT}" "1" "--ref sets REF_EXPLICIT"

    parse_args --uninstall
    assert_eq "${MODE}" "uninstall" "--uninstall flag"

    local help_out
    help_out="$(parse_args --help)"
    assert_contains "${help_out}" "--cpu" "--help mentions --cpu"
    assert_contains "${help_out}" "--uninstall" "--help mentions --uninstall"
    assert_contains "${help_out}" "--ref" "--help mentions --ref"

    if ( parse_args --bogus >/dev/null 2>&1 ); then
        echo "expected --bogus to fail" >&2
        return 1
    fi
    if ( parse_args --ref >/dev/null 2>&1 ); then
        echo "expected bare --ref to fail" >&2
        return 1
    fi
}

test_detect_pkg_manager() {
    local dir pm
    for pair in "pacman:pacman" "apt-get:apt" "dnf:dnf" "zypper:zypper"; do
        local bin="${pair%%:*}"
        local expected="${pair##*:}"
        dir="${TEST_TMP}/pm_${expected}"
        make_stub "${dir}" "${bin}"
        pm="$(PATH="${dir}" detect_pkg_manager)"
        assert_eq "${pm}" "${expected}" "detect ${expected} from ${bin}"
    done

    local empty_dir="${TEST_TMP}/pm_empty"
    mkdir -p "${empty_dir}"
    if PATH="${empty_dir}" detect_pkg_manager >/dev/null 2>&1; then
        echo "expected detect_pkg_manager to fail when no pkg manager exists" >&2
        return 1
    fi
}

test_core_and_vulkan_packages_including_fedora_ffmpeg_guard() {
    local empty_dir="${TEST_TMP}/no_ffmpeg"
    mkdir -p "${empty_dir}"
    local with_ffmpeg="${TEST_TMP}/with_ffmpeg"
    make_stub "${with_ffmpeg}" "ffmpeg"

    local p
    p="$(PATH="${empty_dir}" core_packages pacman)"
    assert_contains "${p}" "webkit2gtk-4.1" "pacman webkit"
    assert_contains "${p}" "xdotool" "pacman xdotool"
    assert_contains "${p}" "ffmpeg" "pacman ffmpeg"
    assert_eq "$(vulkan_packages pacman)" "vulkan-headers vulkan-icd-loader shaderc" "pacman vulkan"

    p="$(PATH="${empty_dir}" core_packages apt)"
    assert_contains "${p}" "libwebkit2gtk-4.1-dev" "apt webkit"
    assert_contains "${p}" "libxdo-dev" "apt xdo"
    assert_contains "${p}" "libclang-dev" "apt libclang-dev"
    assert_eq "$(vulkan_packages apt)" "libvulkan-dev glslc" "apt vulkan"

    p="$(PATH="${empty_dir}" core_packages dnf)"
    assert_contains "${p}" "webkit2gtk4.1-devel" "dnf webkit"
    assert_contains "${p}" "libxdo-devel" "dnf xdo"
    assert_contains "${p}" "ffmpeg-free" "dnf includes ffmpeg-free when ffmpeg absent"
    assert_eq "$(vulkan_packages dnf)" "vulkan-headers vulkan-loader-devel glslc" "dnf vulkan"

    p="$(PATH="${with_ffmpeg}" core_packages dnf)"
    assert_not_contains "${p}" "ffmpeg-free" "dnf omits ffmpeg-free when ffmpeg already present"

    p="$(PATH="${empty_dir}" core_packages zypper)"
    assert_contains "${p}" "webkit2gtk3-devel" "zypper webkit"
    assert_not_contains "${p}" "libwebkit2gtk3-devel" "zypper must not use nonexistent libwebkit2gtk3-devel"
    assert_contains "${p}" "xdotool-devel" "zypper xdotool-devel"
    assert_contains "${p}" "ffmpeg" "zypper ffmpeg when absent"
    assert_eq "$(vulkan_packages zypper)" "vulkan-headers vulkan-devel shaderc" "zypper vulkan"
}

test_rustc_version_comparison() {
    local d="${TEST_TMP}/rustc_ver"
    make_stub "${d}" "rustc_old" 'echo "rustc 1.84.1 (e71f9a9a9 2025-01-27)"'
    make_stub "${d}" "rustc_min" 'echo "rustc 1.85.0 (4d91de4e4 2025-02-17)"'
    make_stub "${d}" "rustc_new" 'echo "rustc 1.100.0 (0ef1bc386 2026-11-09)"'

    if rustc_meets_minimum "${d}/rustc_old"; then
        echo "expected 1.84.1 to fail minimum check" >&2
        return 1
    fi
    rustc_meets_minimum "${d}/rustc_min"
    rustc_meets_minimum "${d}/rustc_new"
}

test_ensure_rust_prepends_cargo_bin_over_stale_system_rustc() {
    local fake_sys="${TEST_TMP}/sys_bin"
    local fake_home="${TEST_TMP}/fake_home"
    make_stub "${fake_sys}" "rustc" 'echo "rustc 1.80.0 (051478957 2024-07-21)"'
    make_stub "${fake_sys}" "curl" 'echo "should not call curl" >&2; exit 99'
    make_stub "${fake_home}/.cargo/bin" "rustc" 'echo "rustc 1.90.0 (abc123456 2025-09-01)"'
    make_stub "${fake_home}/.cargo/bin" "cargo" 'echo "cargo 1.90.0"'

    HOME="${fake_home}"
    unset CARGO_HOME || true
    PATH="${fake_sys}:/usr/bin:/bin"
    ensure_rust
    assert_eq "$(command -v rustc)" "${fake_home}/.cargo/bin/rustc" "prepends cargo bin ahead of stale system rustc"
}

test_ensure_rust_respects_cargo_home_and_checks_stable_under_nightly() {
    local custom_cargo="${TEST_TMP}/custom_cargo"
    local state_file="${TEST_TMP}/stable_updated"
    rm -f "${state_file}"

    make_stub "${custom_cargo}/bin" "rustc" "
if [[ \"\${RUSTUP_TOOLCHAIN:-}\" == 'stable' ]]; then
    if [[ -f '${state_file}' ]]; then
        echo 'rustc 1.90.0 (abc123456 2025-09-01)'
    else
        echo 'rustc 1.80.0 (051478957 2024-07-21)'
    fi
else
    echo 'rustc 1.95.0-nightly (deadbeef0 2026-01-01)'
fi
"
    make_stub "${custom_cargo}/bin" "cargo" 'echo "cargo 1.90.0"'
    make_stub "${custom_cargo}/bin" "rustup" "
if [[ \"\$1\" == 'toolchain' && \"\$2\" == 'install' && \"\$3\" == 'stable' ]]; then
    touch '${state_file}'
fi
exit 0
"

    CARGO_HOME="${custom_cargo}"
    PATH="/usr/bin:/bin"
    ensure_rust
    [[ -f "${state_file}" ]] || { echo "expected rustup toolchain install stable to run when stable < 1.85 even if nightly active" >&2; return 1; }
    assert_eq "$(command -v rustc)" "${custom_cargo}/bin/rustc" "prepends CARGO_HOME/bin"
}

test_ensure_rust_prepends_cargo_bin_after_distro_rustup_update() {
    local fake_sys="${TEST_TMP}/distro_rustup_sys"
    local custom_cargo="${TEST_TMP}/distro_rustup_cargo"
    rm -rf "${custom_cargo}"

    make_stub "${fake_sys}" "rustc" 'echo "rustc 1.80.0 (051478957 2024-07-21)"'
    make_stub "${fake_sys}" "rustup" "
if [[ \"\$1\" == 'toolchain' && \"\$2\" == 'install' ]]; then
    mkdir -p '${custom_cargo}/bin'
    printf '#!/usr/bin/env bash\necho \"rustc 1.90.0 (abc123456 2025-09-01)\"\n' > '${custom_cargo}/bin/rustc'
    printf '#!/usr/bin/env bash\necho \"cargo 1.90.0\"\n' > '${custom_cargo}/bin/cargo'
    chmod +x '${custom_cargo}/bin/rustc' '${custom_cargo}/bin/cargo'
fi
exit 0
"

    CARGO_HOME="${custom_cargo}"
    PATH="${fake_sys}:/usr/bin:/bin"
    ensure_rust
    assert_eq "$(command -v rustc)" "${custom_cargo}/bin/rustc" "prepends newly created CARGO_HOME/bin after distro rustup runs"
}

test_vulkan_fallback_to_cpu_when_glslc_missing() {
    local mock_bin="${TEST_TMP}/no_glslc"
    mkdir -p "${mock_bin}"
    PATH="${mock_bin}:/usr/bin:/bin"

    # Override command -v check by hiding any host glslc via custom helper override
    has_glslc() { return 1; }

    local calls_file="${TEST_TMP}/root_calls"
    : > "${calls_file}"
    run_root() {
        printf '%s\n' "$*" >> "${calls_file}"
        if [[ "$*" == *"libvulkan-dev"* || "$*" == *"glslc"* ]]; then
            return 1
        fi
        return 0
    }

    CPU_ONLY=0
    install_system_deps apt
    assert_eq "${CPU_ONLY}" "1" "falls back to CPU_ONLY=1 when Vulkan packages fail"
    assert_contains "$(cat "${calls_file}")" "libwebkit2gtk-4.1-dev" "core apt packages were still installed"
}

test_check_environment_refuses_sudo_user() {
    local err_out
    if err_out="$(EUID_OVERRIDE=0 SUDO_USER=alice UNAME_OVERRIDE=Linux check_environment 2>&1)"; then
        echo "expected check_environment to refuse SUDO_USER" >&2
        return 1
    fi
    assert_contains "${err_out}" "without sudo" "helpful sudo error message"

    if err_out="$(EUID_OVERRIDE=1000 SUDO_USER="" UNAME_OVERRIDE=Darwin check_environment 2>&1)"; then
        echo "expected check_environment to refuse Darwin" >&2
        return 1
    fi
    assert_contains "${err_out}" "Linux" "helpful Linux-only message"

    # Genuine root container (no SUDO_USER) on Linux is permitted
    EUID_OVERRIDE=0 SUDO_USER="" UNAME_OVERRIDE=Linux check_environment
}

test_piped_execution_runs_help_under_strict_mode() {
    local out
    out="$(cat "${INSTALL_SH}" | bash -s -- --help)"
    assert_contains "${out}" "Usage:" "piped --help prints usage"
    assert_contains "${out}" "--cpu" "piped --help lists --cpu"
}

test_prepare_source_and_build_flags() {
    local tmp_work="${TEST_TMP}/build_work"
    mkdir -p "${tmp_work}"

    # Local checkout detected when REF_EXPLICIT=0
    REF_EXPLICIT=0
    local src
    src="$(cd "${REPO_ROOT}" && prepare_source "${tmp_work}")"
    assert_eq "${src}" "${REPO_ROOT}" "uses local checkout when run inside repo without --ref"

    # build_lecturise passes --no-default-features iff CPU_ONLY=1
    local mock_cargo="${TEST_TMP}/mock_cargo"
    local log_file="${TEST_TMP}/cargo_args.log"
    make_stub "${mock_cargo}" "cargo" "printf '%s|%s\n' \"\${CARGO_TARGET_DIR:-}\" \"\$*\" >> '${log_file}'"
    PATH="${mock_cargo}:${PATH}"

    CPU_ONLY=0
    build_lecturise "${REPO_ROOT}" "${tmp_work}/target_gpu"
    CPU_ONLY=1
    build_lecturise "${REPO_ROOT}" "${tmp_work}/target_cpu"

    local lines
    lines="$(cat "${log_file}")"
    assert_contains "${lines}" "${tmp_work}/target_gpu|build --release -p lecturise" "GPU build args"
    assert_not_contains "$(head -n 1 "${log_file}")" "--no-default-features" "GPU build omits --no-default-features"
    assert_contains "$(tail -n 1 "${log_file}")" "--no-default-features" "CPU build passes --no-default-features"
}

test_install_and_uninstall_in_temp_prefix() {
    local prefix="${TEST_TMP}/prefix"
    local lectures="${TEST_TMP}/Lectures"
    local dummy_bin="${TEST_TMP}/dummy_lecturise"
    mkdir -p "${prefix}" "${lectures}"
    echo "lecture data" > "${lectures}/keep.txt"
    printf '#!/usr/bin/env bash\necho ok\n' > "${dummy_bin}"
    chmod +x "${dummy_bin}"

    PREFIX="${prefix}"
    install_artifacts "${dummy_bin}" "${REPO_ROOT}"

    [[ -x "${prefix}/bin/lecturise" ]] || { echo "binary not installed/executable" >&2; return 1; }
    [[ -f "${prefix}/share/applications/lecturise.desktop" ]] || { echo "desktop file missing" >&2; return 1; }
    [[ -f "${prefix}/share/icons/hicolor/scalable/apps/lecturise.svg" ]] || { echo "svg icon missing" >&2; return 1; }
    assert_contains "$(cat "${prefix}/share/applications/lecturise.desktop")" "Exec=${prefix}/bin/lecturise" "desktop Exec matches PREFIX"
    desktop-file-validate "${prefix}/share/applications/lecturise.desktop"

    local uninstall_out
    uninstall_out="$(uninstall_lecturise 2>&1)"
    assert_contains "${uninstall_out}" "Lectures" "uninstall notes user data preserved"

    [[ ! -e "${prefix}/bin/lecturise" ]] || { echo "binary not removed" >&2; return 1; }
    [[ ! -e "${prefix}/share/applications/lecturise.desktop" ]] || { echo "desktop file not removed" >&2; return 1; }
    [[ ! -e "${prefix}/share/icons/hicolor/scalable/apps/lecturise.svg" ]] || { echo "svg icon not removed" >&2; return 1; }
    [[ -f "${lectures}/keep.txt" ]] || { echo "user data was touched" >&2; return 1; }
}

test_check_llm_cli_messages() {
    local with_gemini="${TEST_TMP}/llm_gemini"
    local empty_dir="${TEST_TMP}/llm_empty"
    make_stub "${with_gemini}" "gemini"
    mkdir -p "${empty_dir}"

    local out
    out="$(PATH="${with_gemini}" check_llm_cli 2>&1)"
    assert_contains "${out}" "gemini" "reports detected gemini CLI"

    out="$(PATH="${empty_dir}" check_llm_cli 2>&1)"
    assert_contains "${out}" "claude" "reminder mentions claude"
    assert_contains "${out}" "gemini" "reminder mentions gemini"
    assert_contains "${out}" "agy" "reminder mentions agy"
}

run_test test_parse_args_defaults_and_flags
run_test test_detect_pkg_manager
run_test test_core_and_vulkan_packages_including_fedora_ffmpeg_guard
run_test test_rustc_version_comparison
run_test test_ensure_rust_prepends_cargo_bin_over_stale_system_rustc
run_test test_ensure_rust_respects_cargo_home_and_checks_stable_under_nightly
run_test test_ensure_rust_prepends_cargo_bin_after_distro_rustup_update
run_test test_vulkan_fallback_to_cpu_when_glslc_missing
run_test test_check_environment_refuses_sudo_user
run_test test_piped_execution_runs_help_under_strict_mode
run_test test_prepare_source_and_build_flags
run_test test_install_and_uninstall_in_temp_prefix
run_test test_check_llm_cli_messages

printf '\nSummary: %d passed, %d failed\n' "${PASS_COUNT}" "${FAIL_COUNT}"
[[ "${FAIL_COUNT}" -eq 0 ]]
