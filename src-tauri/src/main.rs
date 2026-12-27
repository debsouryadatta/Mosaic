// Without this, Windows opens a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Decided before anything touches Tauri, which needs a display to start.
    if std::env::args_os().any(|arg| arg == "--headless") {
        std::process::exit(mosaic_lib::headless::run_cli());
    }
    mosaic_lib::run();
}
