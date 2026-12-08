# Lecturise

Desktop app (Rust + Dioxus) that turns Panopto lectures into interactive study documents: download, transcribe locally with whisper, summarise with Claude, render to a self-contained HTML file.

## System dependencies

- `webkit2gtk-4.1`, `gtk3`
- `ffmpeg`
- `cmake`, `clang`
- the `claude` CLI, signed in

## Run

```
cargo run -p lecturise
```
