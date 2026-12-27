//! System doctor: detects the OS, checks every dependency the receiver needs,
//! and prints the exact install command for the detected package manager.

use crate::config::Config;
use crate::input;
use serde_json::json;
use std::sync::Arc;

pub const OK: &str = "ok";
pub const WARN: &str = "warn";
pub const MISS: &str = "missing";
pub const INFO: &str = "info";

/// tool -> {package manager: package}
pub static TOOL_PACKAGES: &[(&str, &[(&str, &str)])] = &[
    (
        "wl-copy",
        &[
            ("dnf", "wl-clipboard"),
            ("apt", "wl-clipboard"),
            ("pacman", "wl-clipboard"),
            ("zypper", "wl-clipboard"),
            ("apk", "wl-clipboard"),
        ],
    ),
    (
        "xclip",
        &[
            ("dnf", "xclip"),
            ("apt", "xclip"),
            ("pacman", "xclip"),
            ("zypper", "xclip"),
            ("apk", "xclip"),
        ],
    ),
    (
        "xsel",
        &[
            ("dnf", "xsel"),
            ("apt", "xsel"),
            ("pacman", "xsel"),
            ("zypper", "xsel"),
            ("apk", "xsel"),
        ],
    ),
    (
        "pactl",
        &[
            ("dnf", "pulseaudio-utils"),
            ("apt", "pulseaudio-utils"),
            ("pacman", "libpulse"),
            ("zypper", "pulseaudio-utils"),
            ("apk", "pulseaudio-utils"),
        ],
    ),
    (
        "paplay",
        &[
            ("dnf", "pulseaudio-utils"),
            ("apt", "pulseaudio-utils"),
            ("pacman", "libpulse"),
            ("zypper", "pulseaudio-utils"),
            ("apk", "pulseaudio-utils"),
        ],
    ),
    (
        "parec",
        &[
            ("dnf", "pulseaudio-utils"),
            ("apt", "pulseaudio-utils"),
            ("pacman", "libpulse"),
            ("zypper", "pulseaudio-utils"),
            ("apk", "pulseaudio-utils"),
        ],
    ),
    (
        "setfacl",
        &[
            ("dnf", "acl"),
            ("apt", "acl"),
            ("pacman", "acl"),
            ("zypper", "acl"),
            ("apk", "acl"),
        ],
    ),
];

pub static MANAGER_IDS: &[(&str, &[&str])] = &[
    (
        "dnf",
        &[
            "fedora",
            "rhel",
            "centos",
            "rocky",
            "almalinux",
            "nobara",
            "korora",
        ],
    ),
    (
        "apt",
        &[
            "debian",
            "ubuntu",
            "linuxmint",
            "pop",
            "kali",
            "raspbian",
            "deepin",
            "neon",
            "zorin",
        ],
    ),
    (
        "pacman",
        &["arch", "manjaro", "endeavouros", "garuda", "artix"],
    ),
    (
        "zypper",
        &["opensuse-leap", "opensuse-tumbleweed", "opensuse", "sles"],
    ),
    ("apk", &["alpine", "postmarketos"]),
];

pub fn manager_install(manager: &str, packages: &[String]) -> String {
    let tmpl = match manager {
        "dnf" => "sudo dnf install {}",
        "apt" => "sudo apt install {}",
        "pacman" => "sudo pacman -S --needed {}",
        "zypper" => "sudo zypper install {}",
        "apk" => "sudo apk add {}",
        _ => "sudo apt install {}",
    };
    tmpl.replace("{}", &packages.join(" "))
}

pub const UDEV_RULE: &str = concat!(
    "sudo sh -c 'echo \"KERNEL==\\\"uinput\\\", MODE=\\\"0660\\\", GROUP=\\\"input\\\"\"",
    " > /etc/udev/rules.d/99-moob-uinput.rules'"
);

#[derive(Debug, Clone)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub status: &'static str,
    pub detail: String,
    pub fix: Option<String>,
}

impl Check {
    pub fn ok(&self) -> bool {
        self.status == OK || self.status == INFO
    }
}

#[derive(Debug, Clone, Default)]
pub struct OsInfo {
    pub system: String,
    pub distro_id: String,
    pub distro_name: String,
    pub version: String,
    pub manager: String,
}

impl OsInfo {
    pub fn label(&self) -> String {
        if self.system != "Linux" {
            if self.system == "Darwin" {
                return "macOS".into();
            }
            return self.system.clone();
        }
        let mut bits = vec![if self.distro_name.is_empty() {
            self.distro_id.clone()
        } else {
            self.distro_name.clone()
        }];
        if !self.version.is_empty() {
            bits.push(self.version.clone());
        }
        bits.join(" ")
    }
}

fn read_os_release(path: &str) -> std::collections::HashMap<String, String> {
    let mut data = std::collections::HashMap::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
                data.insert(k.trim().to_string(), v);
            }
        }
    }
    data
}

pub fn detect_os() -> OsInfo {
    let system = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        other => other,
    }
    .to_string();
    let mut info = OsInfo {
        system: system.clone(),
        ..Default::default()
    };
    if system == "Linux" {
        let rel = read_os_release("/etc/os-release");
        info.distro_id = rel.get("ID").cloned().unwrap_or_default().to_lowercase();
        info.distro_name = rel
            .get("NAME")
            .cloned()
            .unwrap_or_else(|| info.distro_id.clone());
        info.version = rel.get("VERSION_ID").cloned().unwrap_or_default();
        let mut ids: Vec<String> = vec![info.distro_id.clone()];
        ids.extend(
            rel.get("ID_LIKE")
                .map(|s| {
                    s.to_lowercase()
                        .split_whitespace()
                        .map(|x| x.to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        );
        for (manager, family) in MANAGER_IDS {
            if ids.iter().any(|id| family.contains(&id.as_str())) {
                info.manager = manager.to_string();
                break;
            }
        }
        if info.manager.is_empty() {
            info.manager = if crate::clipboard::which_bin("apt").is_ok() {
                "apt".into()
            } else if crate::clipboard::which_bin("dnf").is_ok() {
                "dnf".into()
            } else {
                String::new()
            };
        }
    } else if system == "Darwin" {
        info.distro_name = "macOS".into();
        info.manager = "brew".into();
    }
    info
}

fn have(tool: &str) -> bool {
    crate::clipboard::which_bin(tool).is_ok()
}

pub struct Doctor {
    pub os_info: OsInfo,
}

impl Doctor {
    pub fn new() -> Doctor {
        Doctor {
            os_info: detect_os(),
        }
    }

    pub fn fix_for(&self, tools: &[&str]) -> Option<String> {
        let pm = &self.os_info.manager;
        let mut pkgs: Vec<String> = Vec::new();
        for tool in tools {
            if let Some((_, managers)) = TOOL_PACKAGES.iter().find(|(t, _)| t == tool) {
                if let Some((_, pkg)) = managers.iter().find(|(m, _)| m == pm) {
                    let pkg = pkg.to_string();
                    if !pkgs.contains(&pkg) {
                        pkgs.push(pkg);
                    }
                }
            }
        }
        if pkgs.is_empty() {
            return None;
        }
        Some(manager_install(pm, &pkgs))
    }

    pub fn check_session(&self) -> Check {
        let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        if session == "wayland" || session == "x11" {
            return Check {
                id: "session",
                title: "Desktop session",
                status: OK,
                detail: session,
                fix: None,
            };
        }
        if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return Check {
                id: "session",
                title: "Desktop session",
                status: WARN,
                detail: "unknown session type but a display was detected".into(),
                fix: None,
            };
        }
        Check {
            id: "session",
            title: "Desktop session",
            status: MISS,
            detail: "not a graphical session".into(),
            fix: Some("Run moob from inside your desktop login session".into()),
        }
    }

    pub fn check_uinput(&self) -> Vec<Check> {
        let mut checks = Vec::new();
        if self.os_info.system != "Linux" {
            checks.push(Check {
                id: "uinput",
                title: "uinput (Linux only)",
                status: INFO,
                detail: "not applicable here".into(),
                fix: None,
            });
            return checks;
        }
        let path = std::path::Path::new("/dev/uinput");
        if path.exists() {
            checks.push(Check {
                id: "uinput-dev",
                title: "/dev/uinput device",
                status: OK,
                detail: "present".into(),
                fix: None,
            });
            let writable = std::fs::OpenOptions::new().write(true).open(path).is_ok();
            if writable {
                checks.push(Check {
                    id: "uinput-access",
                    title: "uinput write access",
                    status: OK,
                    detail: "current user may write".into(),
                    fix: None,
                });
            } else {
                let user = std::env::var("USER").unwrap_or_else(|_| "$USER".into());
                checks.push(Check {
                    id: "uinput-access",
                    title: "uinput write access",
                    status: MISS,
                    detail: format!("{user} cannot write /dev/uinput"),
                    fix: Some(format!(
                        "sudo setfacl -m u:{user}:rw /dev/uinput\n\
                         {UDEV_RULE}   # permanent rule\n\
                         sudo usermod -aG input $USER   # then re-login"
                    )),
                });
            }
        } else {
            checks.push(Check {
                id: "uinput-dev",
                title: "/dev/uinput device",
                status: MISS,
                detail: "kernel module not loaded".into(),
                fix: Some(format!(
                    "sudo modprobe uinput\n\
                     sudo sh -c 'echo uinput > /etc/modules-load.d/uinput.conf'   # load at boot\n\
                     {UDEV_RULE}\nsudo usermod -aG input $USER"
                )),
            });
        }
        checks
    }

    pub fn check_x11(&self) -> Check {
        if std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
            && std::env::var_os("DISPLAY").is_none()
        {
            return Check {
                id: "x11",
                title: "X11 backend (fallback)",
                status: INFO,
                detail: "Wayland session: uinput is used instead".into(),
                fix: None,
            };
        }
        if let Some(display) = std::env::var_os("DISPLAY") {
            return Check {
                id: "x11",
                title: "X11 backend",
                status: OK,
                detail: format!("DISPLAY={}", display.to_string_lossy()),
                fix: None,
            };
        }
        Check {
            id: "x11",
            title: "X11 backend (fallback)",
            status: WARN,
            detail: "DISPLAY unset; on Linux uinput covers Wayland".into(),
            fix: None,
        }
    }

    pub fn check_clipboard(&self) -> Check {
        let tool = crate::clipboard::available();
        if let Some(tool) = tool {
            return Check {
                id: "clipboard",
                title: "Unicode text tool",
                status: OK,
                detail: tool.to_string(),
                fix: None,
            };
        }
        if self.os_info.system == "Windows" {
            return Check {
                id: "clipboard",
                title: "Unicode text tool",
                status: OK,
                detail: "native KEYEVENTF_UNICODE typing".into(),
                fix: None,
            };
        }
        if self.os_info.system == "Darwin" {
            return Check {
                id: "clipboard",
                title: "Unicode text tool",
                status: OK,
                detail: "native CGEvent typing".into(),
                fix: None,
            };
        }
        Check {
            id: "clipboard",
            title: "Unicode text tool",
            status: MISS,
            detail: "wl-copy/xclip/xsel not found".into(),
            fix: self.fix_for(&["wl-copy", "xclip"]),
        }
    }

    pub fn check_pulse(&self) -> Vec<Check> {
        let mut checks = Vec::new();
        if self.os_info.system != "Linux" {
            checks.push(Check {
                id: "pulse",
                title: "PipeWire/PulseAudio tools (Linux only)",
                status: INFO,
                detail: "v2 uses the native audio backend on this system".into(),
                fix: None,
            });
            return checks;
        }
        let tools = ["pactl", "paplay", "parec"];
        let missing: Vec<&str> = tools.iter().copied().filter(|t| !have(t)).collect();
        if !missing.is_empty() {
            checks.push(Check {
                id: "pulse-tools",
                title: "PipeWire/PulseAudio tools",
                status: MISS,
                detail: "missing: ".to_string() + &missing.join(", "),
                fix: self.fix_for(&missing),
            });
        } else {
            checks.push(Check {
                id: "pulse-tools",
                title: "PipeWire/PulseAudio tools",
                status: OK,
                detail: "pactl, paplay, parec available".into(),
                fix: None,
            });
            match std::process::Command::new("pactl")
                .arg("info")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .output()
            {
                Ok(out) if out.status.success() => {
                    let server = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .find_map(|l| l.strip_prefix("Server Name:").map(|s| s.trim().to_string()))
                        .unwrap_or_else(|| "audio server".into());
                    checks.push(Check {
                        id: "pulse-server",
                        title: "Audio server reachable",
                        status: OK,
                        detail: server,
                        fix: None,
                    });
                }
                _ => checks.push(Check {
                    id: "pulse-server",
                    title: "Audio server reachable",
                    status: MISS,
                    detail: "pactl info failed".into(),
                    fix: Some(
                        "Make sure PipeWire/PulseAudio is running in your desktop session".into(),
                    ),
                }),
            }
        }
        checks
    }

    pub fn check_backend(&self) -> (Check, Option<Arc<dyn input::InputBackend>>) {
        let choice = input::create_backend(false, false);
        match choice.backend {
            Some(backend) => {
                let count = input::supported_codes(backend.as_ref());
                (
                    Check {
                        id: "backend",
                        title: "Input backend",
                        status: OK,
                        detail: format!("{} ({count} keys ready)", choice.name),
                        fix: None,
                    },
                    Some(backend),
                )
            }
            None => {
                let text = choice
                    .messages
                    .iter()
                    .filter(|m| m.level == "error")
                    .map(|m| m.text.clone())
                    .collect::<Vec<_>>()
                    .join("; ");
                let text = if text.is_empty() {
                    "no input backend available".into()
                } else {
                    text
                };
                let fix = choice.messages.iter().find_map(|m| m.fix.clone());
                (
                    Check {
                        id: "backend",
                        title: "Input backend",
                        status: MISS,
                        detail: text,
                        fix,
                    },
                    None,
                )
            }
        }
    }

    pub fn run(&self) -> Vec<Check> {
        let mut checks = vec![self.check_session()];
        checks.extend(self.check_uinput());
        checks.push(self.check_x11());
        checks.push(self.check_clipboard());
        checks.extend(self.check_pulse());
        let (backend_check, _) = self.check_backend();
        checks.push(backend_check);
        checks
    }

    pub fn report(&self, checks: Option<Vec<Check>>) -> String {
        let checks = checks.unwrap_or_else(|| self.run());
        let icon = |s: &str| match s {
            OK => "[ OK ]",
            WARN => "[WARN]",
            MISS => "[FAIL]",
            _ => "[INFO]",
        };
        let mut out = vec![
            format!(
                "moob {} doctor — {} · package manager: {}",
                env!("CARGO_PKG_VERSION"),
                self.os_info.label(),
                if self.os_info.manager.is_empty() {
                    "unknown".to_string()
                } else {
                    self.os_info.manager.clone()
                }
            ),
            String::new(),
        ];
        for c in &checks {
            let mut line = format!("{} {}", icon(c.status), c.title);
            if !c.detail.is_empty() {
                line.push_str(&format!(" — {}", c.detail));
            }
            out.push(line);
            if let Some(fix) = &c.fix {
                for fx in fix.split('\n') {
                    out.push(format!("         → {fx}"));
                }
            }
        }
        out.push(String::new());
        if self.os_info.system == "Linux" && !self.os_info.manager.is_empty() {
            let mut pkgs: Vec<String> = Vec::new();
            for tool in ["wl-copy", "xclip", "pactl"] {
                if let Some((_, managers)) = TOOL_PACKAGES.iter().find(|(t, _)| *t == tool) {
                    if let Some((_, pkg)) =
                        managers.iter().find(|(m, _)| *m == self.os_info.manager)
                    {
                        let pkg = pkg.to_string();
                        if !pkgs.contains(&pkg) {
                            pkgs.push(pkg);
                        }
                    }
                }
            }
            if !pkgs.is_empty() {
                out.push("One command to install everything missing (most systems):".into());
                out.push(format!(
                    "  {}",
                    manager_install(&self.os_info.manager, &pkgs)
                ));
                out.push(String::new());
            }
        }
        if checks.iter().any(|c| !c.ok()) {
            out.push("Fix the [FAIL] items above, then run: moob doctor".into());
        } else {
            out.push(
                "All good. Start with: moob serve --host 0.0.0.0 --virtual-mic --system-audio"
                    .into(),
            );
        }
        out.join("\n")
    }

    pub fn to_json(&self, checks: Option<Vec<Check>>) -> String {
        let checks = checks.unwrap_or_else(|| self.run());
        let payload = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "os": self.os_info.label(),
            "package_manager": self.os_info.manager,
            "ok": checks.iter().all(|c| c.ok()),
            "checks": checks.iter().map(|c| json!({
                "id": c.id, "title": c.title, "status": c.status,
                "detail": c.detail, "fix": c.fix,
            })).collect::<Vec<_>>(),
        });
        serde_json::to_string_pretty(&payload).unwrap_or_default()
    }
}

impl Default for Doctor {
    fn default() -> Self {
        Self::new()
    }
}

pub struct StartupReport {
    pub lines: Vec<String>,
    pub critical: bool,
}

pub fn startup_check(config: &Config, choice: Option<&input::BackendChoice>) -> StartupReport {
    let doctor = Doctor::new();
    let mut lines = Vec::new();
    let mut critical = false;
    let add = |level: &str,
               text: String,
               fix: Option<String>,
               lines: &mut Vec<String>,
               critical: &mut bool| {
        let prefix = match level {
            "error" => "[FAIL]",
            "warn" => "[WARN]",
            "info" => "[INFO]",
            _ => "[ OK ]",
        };
        lines.push(format!("{prefix} {text}"));
        if let Some(fix) = fix {
            for fx in fix.split('\n') {
                lines.push(format!("       → {fx}"));
            }
        }
        if level == "error" {
            *critical = true;
        }
    };

    let choice = match choice {
        Some(c) => c,
        None => {
            return StartupReport {
                lines,
                critical: true,
            }
        }
    };
    if choice.backend.is_none() {
        for m in &choice.messages {
            add(
                m.level,
                m.text.clone(),
                m.fix.clone(),
                &mut lines,
                &mut critical,
            );
        }
        add(
            "error",
            "No input backend is available on this system — see \"moob doctor\"".into(),
            None,
            &mut lines,
            &mut critical,
        );
        return StartupReport { lines, critical };
    }
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
    lines.push(format!(
        "[ OK ] Input backend: {} (session: {session})",
        choice.name
    ));
    for m in &choice.messages {
        add(
            m.level,
            m.text.clone(),
            m.fix.clone(),
            &mut lines,
            &mut critical,
        );
    }
    let tool = crate::clipboard::available();
    if let Some(tool) = tool {
        lines.push(format!("[ OK ] Unicode text: {tool}"));
    } else if cfg!(windows) || cfg!(target_os = "macos") {
        lines.push("[ OK ] Unicode text: native typing".into());
    } else {
        add(
            "warn",
            "Unicode paste disabled (no wl-copy/xclip/xsel) — \
             physical-key typing still works"
                .into(),
            doctor.fix_for(&["wl-copy", "xclip"]),
            &mut lines,
            &mut critical,
        );
    }
    if config.speaker_ready() && doctor.os_info.system == "Linux" {
        let missing: Vec<&str> = ["pactl", "paplay", "parec"]
            .iter()
            .copied()
            .filter(|t| !have(t))
            .collect();
        if !missing.is_empty() {
            add(
                "warn",
                format!(
                    "Audio features disabled: missing tools {}",
                    missing.join(", ")
                ),
                doctor.fix_for(&missing),
                &mut lines,
                &mut critical,
            );
        } else {
            let mut line = "[ OK ] Audio: PipeWire/PulseAudio tools found".to_string();
            if config.virtual_mic {
                line.push_str(" — microphone route: virtual sink");
            }
            if config.system_audio {
                line.push_str(" — system audio: default monitor");
            }
            lines.push(line);
        }
    }
    if !config.virtual_mic {
        lines.push(
            "[INFO] Phone microphone plays on the default output device \
             (Linux: --virtual-mic makes it a real microphone in apps)"
                .into(),
        );
    }
    if !config.speaker_ready() {
        lines.push(
            "[INFO] System audio needs --system-audio (Linux/Windows) or --speaker-in".into(),
        );
    }
    if config.host == "127.0.0.1" || config.host == "localhost" || config.host == "::1" {
        lines.push(
            "[INFO] Listening on localhost only — add --host 0.0.0.0 to let your phone connect"
                .into(),
        );
    }
    StartupReport { lines, critical }
}
