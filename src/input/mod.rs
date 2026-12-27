#![allow(dead_code)]
//! Input injection backends and backend selection (v1-compatible messages).

pub mod keymap;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "linux")]
pub mod uinput;
#[cfg(windows)]
pub mod win;
#[cfg(target_os = "linux")]
pub mod x11;

use std::sync::Arc;

/// Opaque per-backend key token (session tracks code -> token while held).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyToken {
    #[cfg(target_os = "linux")]
    LinuxUinput(u16),
    #[cfg(target_os = "linux")]
    X11Keycode(u8),
    #[cfg(target_os = "linux")]
    X11Keysym(u32),
    #[cfg(windows)]
    WinVk(u16),
    #[cfg(target_os = "macos")]
    MacVk(u8),
    #[cfg(target_os = "macos")]
    MacNx(i64),
    /// Test-only token used by the integration harness.
    TestKey(String),
}

/// Mouse button ids (session validates names against left/middle/right).
pub const BUTTONS: &[&str] = &["left", "middle", "right"];

pub trait InputBackend: Send + Sync {
    fn name(&self) -> &'static str;
    fn key(&self, code: &str) -> Result<KeyToken, String>;
    fn press(&self, token: &KeyToken, repeat: bool) -> Result<(), String>;
    fn release(&self, token: &KeyToken) -> Result<(), String>;
    /// `button` is 0=left, 1=middle, 2=right.
    fn press_button(&self, button: u8) -> Result<(), String>;
    fn release_button(&self, button: u8) -> Result<(), String>;
    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String>;
    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String>;
    fn type_text(&self, text: &str) -> Result<(), String>;
}

/// Diagnostic printed by doctor / the startup system check.
#[derive(Debug, Clone)]
pub struct BackendMessage {
    pub level: &'static str, // "error" | "warn" | "info"
    pub text: String,
    pub fix: Option<String>, // exact copy-paste command for the detected system
}

impl BackendMessage {
    pub fn error(text: impl Into<String>, fix: Option<String>) -> Self {
        BackendMessage {
            level: "error",
            text: text.into(),
            fix,
        }
    }
    pub fn warn(text: impl Into<String>) -> Self {
        BackendMessage {
            level: "warn",
            text: text.into(),
            fix: None,
        }
    }
}

#[derive(Clone)]
pub struct BackendChoice {
    pub backend: Option<Arc<dyn InputBackend>>,
    pub name: String,
    pub messages: Vec<BackendMessage>,
}

pub fn on_wayland() -> bool {
    std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Pick the best available injection backend. Never panics: failures become
/// BackendMessage items with exact fix commands.
pub fn create_backend(force_uinput: bool, force_x11: bool) -> BackendChoice {
    if force_uinput && force_x11 {
        return BackendChoice {
            backend: None,
            name: "none".into(),
            messages: vec![BackendMessage::error(
                "Choose either --uinput or --x11",
                None,
            )],
        };
    }
    #[cfg(target_os = "linux")]
    {
        let mut messages = Vec::new();
        let prefer_uinput = force_uinput || (!force_x11 && on_wayland());
        if prefer_uinput {
            match uinput::UinputBackend::new() {
                Ok(b) => {
                    return BackendChoice {
                        backend: Some(Arc::new(b)),
                        name: "uinput".into(),
                        messages,
                    };
                }
                Err(detail) => {
                    messages.push(uinput_failure_message(&detail));
                    if !force_uinput {
                        messages.push(BackendMessage::warn(
                            "Wayland detected without /dev/uinput access; \
                             XWayland apps may still work through the X11 backend",
                        ));
                        return try_x11(messages);
                    }
                    return BackendChoice {
                        backend: None,
                        name: "none".into(),
                        messages,
                    };
                }
            }
        }
        try_x11(messages)
    }
    #[cfg(windows)]
    {
        return BackendChoice {
            backend: Some(Arc::new(win::WinBackend::new())),
            name: "SendInput".into(),
            messages: Vec::new(),
        };
    }
    #[cfg(target_os = "macos")]
    {
        let mut messages = Vec::new();
        if !macos::ax_trusted() {
            messages.push(BackendMessage::error(
                "Accessibility permission missing: moob cannot inject input",
                Some("System Settings > Privacy & Security > Accessibility > allow your terminal app".into()),
            ));
            return BackendChoice {
                backend: None,
                name: "none".into(),
                messages,
            };
        }
        return BackendChoice {
            backend: Some(Arc::new(macos::MacBackend::new())),
            name: "CGEvent".into(),
            messages,
        };
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        BackendChoice {
            backend: None,
            name: "none".into(),
            messages: vec![BackendMessage::error(
                format!("Unsupported platform: {}", std::env::consts::OS),
                None,
            )],
        }
    }
}

#[cfg(target_os = "linux")]
fn try_x11(mut messages: Vec<BackendMessage>) -> BackendChoice {
    if std::env::var_os("DISPLAY").is_none() {
        messages.push(BackendMessage::error(
            "No graphical session (DISPLAY is unset): cannot inject input",
            Some("Run inside your desktop session, or set up uinput for headless systems".into()),
        ));
        return BackendChoice {
            backend: None,
            name: "none".into(),
            messages,
        };
    }
    match x11::XTestBackend::new() {
        Ok(b) => {
            let name = b.name().to_string();
            BackendChoice {
                backend: Some(Arc::new(b)),
                name,
                messages,
            }
        }
        Err(detail) => {
            messages.push(BackendMessage::error(
                format!("X11/XTest unavailable: {detail}"),
                Some("Install a graphical session (X11) or use Wayland with uinput".into()),
            ));
            BackendChoice {
                backend: None,
                name: "none".into(),
                messages,
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn uinput_failure_message(detail: &str) -> BackendMessage {
    let has_dev = std::path::Path::new("/dev/uinput").exists();
    let writable = has_dev
        && std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .is_ok();
    let fix = if !has_dev {
        Some("sudo modprobe uinput".to_string())
    } else if !writable {
        let user = std::env::var("USER").unwrap_or_else(|_| "$USER".into());
        Some(format!(
            "sudo setfacl -m u:{user}:rw /dev/uinput  # temporary fix (needs \"acl\" package)\n\
             # permanent: create udev rule + input group, then re-login:\n\
             sudo sh -c 'echo \"KERNEL==\\\"uinput\\\", MODE=\\\"0660\\\", GROUP=\\\"input\\\"\" \
             > /etc/udev/rules.d/99-moob-uinput.rules'\n\
             sudo usermod -aG input $USER"
        ))
    } else {
        None
    };
    BackendMessage::error(format!("uinput unavailable: {detail}"), fix)
}

/// Count of client codes this backend can inject (doctor display).
pub fn supported_codes(backend: &dyn InputBackend) -> usize {
    keymap::CLIENT_CODES
        .iter()
        .filter(|c| backend.key(c).is_ok())
        .count()
}
