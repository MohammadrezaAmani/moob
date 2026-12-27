//! Unicode text delivery through the destination clipboard.
//!
//! Same tools as v1: Wayland (wl-clipboard), X11 (xclip/xsel), macOS (pbcopy)
//! and Windows (PowerShell Set-Clipboard via UTF-8 base64 so every Unicode
//! character survives). All calls are async; failures carry an exact fix.

use std::process::Stdio;
use tokio::process::Command;

#[derive(Debug)]
pub struct ClipboardError(pub String);

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn on_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}

fn have(tool: &str) -> bool {
    let Ok(path) = which_bin(tool) else {
        return false;
    };
    path.exists()
}

/// Tiny `which` without external crates.
pub fn which_bin(tool: &str) -> std::io::Result<std::path::PathBuf> {
    let dirs = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&dirs) {
        let cand = dir.join(tool);
        #[cfg(unix)]
        let cand = {
            use std::os::unix::fs::PermissionsExt;
            match std::fs::metadata(&cand) {
                Ok(md) if md.permissions().mode() & 0o111 != 0 => cand,
                _ => continue,
            }
        };
        if cand.is_file() {
            return Ok(cand);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("`{tool}` not found in PATH"),
    ))
}

fn linux_fix() -> String {
    if on_wayland() {
        "sudo dnf install wl-clipboard   # Debian/Ubuntu: sudo apt install wl-clipboard".into()
    } else {
        "sudo dnf install xclip xsel   # Debian/Ubuntu: sudo apt install xclip xsel".into()
    }
}

/// Name of the clipboard tool that would be used right now, or None.
pub fn available() -> Option<&'static str> {
    if cfg!(target_os = "linux") {
        if on_wayland() && have("wl-copy") {
            return Some("wl-copy");
        }
        if have("xclip") {
            return Some("xclip");
        }
        if have("xsel") {
            return Some("xsel");
        }
        return None;
    }
    if cfg!(target_os = "macos") {
        return if have("pbcopy") { Some("pbcopy") } else { None };
    }
    if cfg!(target_os = "windows") {
        return Some("powershell");
    }
    None
}

/// Place `text` on the system clipboard. Raises ClipboardError with a fix.
pub async fn copy_unicode(text: &str) -> Result<(), ClipboardError> {
    let mut cmd;
    let mut stdin_data: Vec<u8> = text.as_bytes().to_vec();
    if cfg!(target_os = "linux") {
        if on_wayland() && have("wl-copy") {
            cmd = Command::new("wl-copy");
            cmd.args(["--type", "text/plain;charset=utf-8"]);
        } else if have("xclip") {
            cmd = Command::new("xclip");
            cmd.args(["-selection", "clipboard", "-in"]);
        } else if have("xsel") {
            cmd = Command::new("xsel");
            cmd.args(["--clipboard", "--input"]);
        } else {
            return Err(ClipboardError(
                "Install wl-clipboard (Wayland) or xclip (X11) for Unicode text. ".to_string()
                    + &linux_fix(),
            ));
        }
    } else if cfg!(target_os = "macos") {
        if !have("pbcopy") {
            return Err(ClipboardError(
                "pbcopy is missing; install macOS developer tools".into(),
            ));
        }
        cmd = Command::new("pbcopy");
    } else if cfg!(target_os = "windows") {
        use base64::Engine;
        stdin_data = base64::engine::general_purpose::STANDARD
            .encode(text.as_bytes())
            .into_bytes();
        cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$s=[Console]::In.ReadToEnd(); \
             Set-Clipboard -Value ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($s)))",
        ]);
    } else {
        return Err(ClipboardError(format!(
            "Clipboard text is not supported on {}",
            std::env::consts::OS
        )));
    }
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| ClipboardError(e.to_string()))?;
    use tokio::io::AsyncWriteExt;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&stdin_data).await;
        stdin.shutdown().await.ok();
    }
    let status = child
        .wait()
        .await
        .map_err(|e| ClipboardError(e.to_string()))?;
    if !status.success() {
        return Err(ClipboardError("clipboard tool failed".into()));
    }
    Ok(())
}
