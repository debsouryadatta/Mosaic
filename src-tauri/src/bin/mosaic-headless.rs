//! Mosaic without a window. Builds without Tauri, GTK or WebKit:
//! `cargo build --no-default-features --bin mosaic-headless`

fn main() {
    std::process::exit(mosaic_lib::headless::run_cli());
}
