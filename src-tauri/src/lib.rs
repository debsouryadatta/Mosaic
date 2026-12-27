//! Mosaic's native backend: read-only device access, the loopback media server, the
//! workspace shared with agents, and storage cleanup.
//!
//! The `desktop` feature adds the Tauri window. Everything else also runs headless.

// Without a window, nothing calls the parts that only its commands use.
#![cfg_attr(not(feature = "desktop"), allow(dead_code))]

/// Prints to stderr. Unlike `eprintln!`, it does not panic when whoever started a headless
/// Mosaic has closed the other end.
macro_rules! log {
    ($($message:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "mosaic: {}", format_args!($($message)*));
    }};
}

mod cache;
mod cli;
mod daemon;
mod devices;
pub mod headless;
mod health;
mod http_server;
mod instance;
mod models;
mod platform;
mod preview;
mod probe;
mod pull;
mod range;
mod state;
mod storage;
mod thumbs;
mod tools;
mod urls;
mod workspace;

#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
pub use desktop::run;
