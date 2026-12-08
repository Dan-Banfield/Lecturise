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
    let window = WindowBuilder::new()
        .with_title("Lecturise")
        .with_inner_size(LogicalSize::new(1200.0, 800.0));
    let cfg = Config::new()
        .with_menu(None)
        .with_asynchronous_custom_protocol("lecturise", protocol::handler)
        .with_window(window)
        .with_custom_head(format!("<style>{}</style>", theme::APP_CSS));
    dioxus::LaunchBuilder::desktop()
        .with_cfg(cfg)
        .launch(ui::App);
}
