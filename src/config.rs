//! Runtime configuration shared by all modules (mirrors the v1 CLI surface).
#![allow(dead_code)]

use base64::Engine;

#[derive(Debug, Clone)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub advertise_host: Option<String>,
    pub qr_file: Option<String>,
    pub no_qr: bool,
    pub token: Option<String>,
    pub resolved_token: String,
    pub cert: Option<String>,
    pub key: Option<String>,
    pub html: Option<String>,
    pub uinput: bool,
    pub x11: bool,
    pub virtual_mic: bool,
    pub system_audio: bool,
    pub mic_out: Option<String>,
    pub speaker_in: Option<String>,
    pub speaker_rate: u32,
    pub speaker_channels: u16,
    pub files_enabled: bool,
    pub files_root: Option<String>,
    pub list_audio: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            host: "127.0.0.1".into(),
            port: 8765,
            advertise_host: None,
            qr_file: None,
            no_qr: false,
            token: None,
            resolved_token: String::new(),
            cert: None,
            key: None,
            html: None,
            uinput: false,
            x11: false,
            virtual_mic: false,
            system_audio: false,
            mic_out: None,
            speaker_in: None,
            speaker_rate: 48000,
            speaker_channels: 2,
            files_enabled: true,
            files_root: None,
            list_audio: false,
        }
    }
}

impl Config {
    /// Fresh random pairing token, `secrets.token_urlsafe(18)`-shaped (24 chars).
    pub fn fresh_token() -> String {
        let mut buf = [0u8; 18];
        getrandom::fill(&mut buf).expect("system RNG unavailable");
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf)
    }

    pub fn mic_ready(&self) -> bool {
        self.virtual_mic || self.mic_out.is_some()
    }

    pub fn speaker_ready(&self) -> bool {
        self.system_audio || self.speaker_in.is_some()
    }
}

/// Resolve the file manager root the same way the v1 receiver did:
/// default `$HOME`, must be an existing directory.
pub fn resolve_files_root(cfg: &Config) -> Option<std::path::PathBuf> {
    if !cfg.files_enabled {
        return None;
    }
    let raw = match &cfg.files_root {
        Some(p) => p.clone(),
        None => std::env::var_os("HOME")?.into_string().ok()?,
    };
    let path = std::path::PathBuf::from(raw);
    match path.canonicalize() {
        Ok(p) if p.is_dir() => Some(p),
        _ => None,
    }
}
