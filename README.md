# Lecturise

Lecturise is a desktop app (Rust + Dioxus) that turns a Panopto/Recap lecture link into an interactive study document. It downloads the audio with ffmpeg, transcribes it locally with Whisper, then asks the local `claude` CLI to write the document in several passes.

A generated document contains:

- prerequisite primers for background you may be missing
- quick checks after each section, with confidence ratings
- worked examples, sliders to play with, and diagrams
- a mixed quiz and flashcards at the end

The design leans on learning science: retrieval practice, confidence calibration, worked examples and spaced review.

## Install (Linux)

```bash
curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash
```

The installer detects your package manager (`pacman`, `apt`, `dnf`, or `zypper`), installs the required system libraries and `ffmpeg`, installs or updates stable Rust via `rustup` if needed, builds Lecturise in a temporary directory, and installs `/usr/local/bin/lecturise` along with a desktop launcher entry and icon.

To skip Vulkan GPU transcription and build CPU-only instead:

```bash
curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash -s -- --cpu
```

To uninstall Lecturise (your `~/Lectures` folder and settings are kept):

```bash
curl -fsSL https://raw.githubusercontent.com/Dan-Banfield/Lecturise/main/install.sh | bash -s -- --uninstall
```

To generate study documents, you also need one supported LLM CLI installed and signed in: `claude` (Claude Code), `gemini` (Gemini CLI), or `agy` (Antigravity CLI).

## Manual build (Arch Linux)

```
sudo pacman -S webkit2gtk-4.1 gtk3 xdotool ffmpeg cmake clang vulkan-headers vulkan-icd-loader shaderc
```

Transcription runs on the GPU through Vulkan, so you also need a Vulkan driver for your GPU (for example `vulkan-intel`). The first build compiles the Vulkan shaders and takes several minutes. With no Vulkan device at runtime, whisper.cpp falls back to the CPU by itself. For a CPU-only build, skip the three Vulkan packages and build with `--no-default-features`:

```
cargo run --release -p lecturise --no-default-features
```

`xdotool` provides `libxdo`, which Dioxus desktop links against; without it the build or launch fails with a link error.

You also need:

- Rust (stable toolchain)
- the Claude Code CLI, installed and signed in (run `claude` once to check)

## Build and run

```
cargo run --release -p lecturise
```

## First use

1. **Settings.** Open Settings and check:
   - Host: your Recap host. Default is `https://newcastle.cloud.panopto.eu`. It also updates when you paste a lecture link.
   - Default background level: how much the document assumes you know (default: second-year Computer Science undergraduate). You can override it per course.
   - Whisper model: "Small English" (fast, default; English only), "Large v3 turbo" (most accurate, much slower) or "Tiny" (fastest, rough). English-only models ignore the spoken-language setting.
   - Keep audio: off by default; the downloaded audio is deleted after transcription.
   - Write study documents in English: on by default; turn it off to keep the lecture's language.
   - Library folder, spoken language (blank auto-detects) and the Claude executable and model are there too.
2. **Sign in to Recap.** A window opens for your university single sign-on. Complete it and the window closes. Only session cookies are kept, in `~/.local/share/lecturise/session.json` (mode 0600). No password is stored.
3. **New lecture.** Paste the lecture's Viewer URL and start.
4. **Watch the progress.** The steps are Download audio, Transcribe speech, Plan the document (outline), Write sections, Check coverage and Build the page. When it finishes, the document opens in the viewer.

The first transcription downloads the Whisper model (about 190 MB for the default). This happens once and is stored in `~/.local/share/lecturise/models`. After that, transcription runs offline on your machine. As a rough guide, a 1 hour lecture takes about 12 to 25 minutes to transcribe on 8 CPU cores; writing the document with Claude takes additional time.

## Where files live

Each lecture gets its own folder: `~/Lectures/<Course>/<YYYY-MM-DD> <Title>/`

| File | What it is |
| --- | --- |
| `meta.json` | Lecture details and the state of each pipeline step |
| `transcript.json` | Timed transcript segments |
| `transcript.txt` | Plain-text transcript |
| `lecture.lmd` | The generated document source (see below) |
| `lecture.html` | The rendered document. Self-contained; opens in any browser |
| `progress.json` | Your saved answers and widget state |
| `gen/` | Intermediate files from the generation passes |

`audio.wav` is only present if you turn on Keep audio. Settings themselves are in `~/.config/lecturise/settings.toml`.

## Pause, resume and retry

- Cancel pauses a running job. The lecture shows as interrupted, also if the app was closed mid-run.
- Resume continues from the last finished step, so nothing already downloaded or transcribed is redone.
- If a step fails, "Retry from here" reruns it and the steps after it.
- Regenerate (in the viewer) rewrites the document from the outline step onward, reusing the existing transcript. It asks you to confirm because it replaces the current document.

## Troubleshooting

- **App won't start, or a link error mentioning xdo or webkit.** Install the packages listed under Requirements, especially `xdotool` and `webkit2gtk-4.1`.
- **"Signed out of Recap — sign in again".** Your session expired. Sign in again, then Resume.
- **"Claude CLI not found".** Install Claude Code and sign in with `claude`. If it is installed somewhere unusual, set the Claude executable in Settings.
- **"ffmpeg not found".** `sudo pacman -S ffmpeg`.
- **Documents come out in another language.** Turn on "Write study documents in English" in Settings, then Regenerate.
- **The sign-in window doesn't close.** Finish the SSO flow until you land on Recap. If it never does, check the Host in Settings matches your university's Recap address.

## Project layout

- `crates/app`: the Dioxus desktop app, settings, sign-in, job pipeline and UI
- `crates/panopto`: Recap URL parsing, session handling, delivery info and audio download
- `crates/transcribe`: Whisper model download and local transcription
- `crates/summarise`: the multi-pass document generation with the `claude` CLI, and its prompts
- `crates/lmd`: the LMD format: parser, widgets and HTML renderer
- `crates/library`: lecture folder layout, `meta.json` and atomic file writes

## The LMD format

`lecture.lmd` is Markdown with a TOML front matter block between `+++` lines (title, course, date, source, duration). Interactive parts are fenced blocks of the form ```` ```widget:<kind> ```` containing JSON. The kinds are `pretest`, `quiz`, `mixed`, `explain`, `worked`, `primer`, `slider`, `diagram`, `flashcards`, `callout` and `sandbox`. The renderer checks each widget and turns the whole file into `lecture.html`.
