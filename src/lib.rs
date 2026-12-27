//! moob — use your phone as a wireless keyboard, touchpad, media remote,
//! microphone and file manager for your computer.
//!
//! v2.0.0 is a complete Rust rewrite: single static binary, zero runtime
//! dependencies, protocol-compatible with the v1 web UI.

pub mod audio;
pub mod cli;
pub mod clipboard;
pub mod config;
pub mod doctor;
pub mod files;
pub mod input;
pub mod pairing;
pub mod server;
pub mod session;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Embedded receiver UI (served at "/" and its v1 alias paths).
pub static UI_HTML: &[u8] = include_bytes!("../assets/moob.html");
/// Embedded file manager page (served at "/files.html").
pub static FILES_HTML: &[u8] = include_bytes!("../assets/files.html");

/// Test/harness accessor for the embedded file manager page.
pub fn server_embedded_files_ui() -> Vec<u8> {
    FILES_HTML.to_vec()
}
