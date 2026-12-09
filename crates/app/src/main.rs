mod auth;
mod deps;
mod pipeline;
mod progress;
mod protocol;
mod settings;
mod signin_child;
mod state;
mod theme;
mod ui;

use dioxus::desktop::{Config, LogicalSize, WindowBuilder};

fn main() {
    // `--signin` runs the SSO window as a separate, non-Dioxus process (see `signin_child`).
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(parsed) = signin_child::parse_args(&args) {
        match parsed {
            Ok(a) => signin_child::run(a),
            Err(msg) => {
                eprintln!("{msg}");
                std::process::exit(1);
            }
        }
    }
    // Applied before the first paint so a dark desktop never flashes light.
    let mode = settings::Settings::load().unwrap_or_default().theme;
    let window = WindowBuilder::new()
        .with_title("Lecturise")
        .with_decorations(false)
        .with_theme(Some(theme::window_theme(mode)))
        .with_inner_size(LogicalSize::new(1200.0, 800.0));
    // Dioxus defaults to setting `WEBKIT_DISABLE_DMABUF_RENDERER=1` and `GDK_BACKEND=x11` on
    // Wayland, which forces WebKitGTK into pure CPU software rendering (`Policy: never`).
    // Keep DMA-BUF enabled for GPU-accelerated rendering; users on drivers that need the
    // workaround can still set `WEBKIT_DISABLE_DMABUF_RENDERER=1` in the environment.
    let cfg = Config::new()
        .with_menu(None)
        .with_disable_dma_buf_on_wayland(false)
        .with_asynchronous_custom_protocol("lecturise", protocol::handler)
        .with_window(window)
        .with_custom_head(format!(
            "<script>document.documentElement.setAttribute('data-theme', '{}');</script>\
             <style>{}</style>",
            theme::effective(mode),
            theme::APP_CSS
        ));
    dioxus::LaunchBuilder::desktop()
        .with_cfg(cfg)
        .launch(ui::App);
}
