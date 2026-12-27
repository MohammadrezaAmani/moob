//! Command line interface: `moob serve|doctor|list-audio|version`.
//!
//! Flags work without the `serve` subcommand too (v1 compatibility):
//! `moob --host 0.0.0.0` runs the receiver.

use crate::audio;
use crate::config::{resolve_files_root, Config};
use crate::doctor;
use crate::input;
use crate::pairing;
use crate::server::{self, http::HttpConn, App};
use std::sync::Arc;
use std::sync::Mutex;

const UI_HTML: &[u8] = include_bytes!("../assets/moob.html");
const FILES_HTML: &[u8] = include_bytes!("../assets/files.html");

pub struct Args {
    pub command: &'static str,
    pub host: String,
    pub advertise_host: Option<String>,
    pub qr_file: Option<String>,
    pub no_qr: bool,
    pub port: u16,
    pub token: Option<String>,
    pub cert: Option<String>,
    pub key: Option<String>,
    pub html: Option<String>,
    pub list_audio: bool,
    pub uinput: bool,
    pub x11: bool,
    pub virtual_mic: bool,
    pub system_audio: bool,
    pub mic_out: Option<String>,
    pub speaker_in: Option<String>,
    pub speaker_rate: u32,
    pub speaker_channels: u16,
    pub files_root: Option<String>,
    pub no_files: bool,
    pub doctor_json: bool,
    pub no_input: bool,
}

const HELP: &str = "\
use your phone as a wireless keyboard, touchpad, media remote, microphone and
file manager for this computer. Run only on a computer you own or administer.

usage: moob [serve [OPTIONS]] | doctor [--json] | list-audio | version

serve options:
  --host HOST             Bind address (default 127.0.0.1; use 0.0.0.0 for the LAN)
  --advertise-host HOST   LAN hostname/IP used by the pairing QR
  --qr-file PATH          Optional path for a private PNG pairing QR
  --no-qr                 Do not print the terminal QR code
  --port N                TCP port (default 8765)
  --token TOKEN           Fixed pairing code (default: fresh random code)
  --cert PATH             TLS certificate (enables wss/https)
  --key PATH              TLS private key
  --html PATH             Serve a custom UI file instead of the bundled one
  --uinput                Force the Linux virtual input device (Wayland)
  --x11                   Force the X11/XTEST backend
  --virtual-mic           Create a temporary PipeWire/PulseAudio virtual microphone (Linux)
  --system-audio          Stream the default Linux/Windows output monitor to the phone
  --mic-out DEVICE        Explicit output device for incoming remote mic audio
  --speaker-in DEVICE     Explicit input/monitor device for outgoing system audio
  --speaker-rate N        System audio sample rate (default 48000)
  --speaker-channels N    System audio channels: 1 or 2 (default 2)
  --files-root PATH       Root folder shared with the phone file manager (default $HOME)
  --no-files              Disable the file manager page and API entirely
";

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let known_commands = ["serve", "doctor", "list-audio", "version"];
    let mut args: Vec<String> = argv.to_vec();
    if args.is_empty() {
        args.push("serve".into());
    } else if argv[0] == "-h" || argv[0] == "--help" {
        print!("{HELP}");
        std::process::exit(0);
    } else if argv[0] == "--version" {
        println!("moob {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0);
    } else if !known_commands.contains(&argv[0].as_str()) {
        args.insert(0, "serve".into());
    }
    let mut it = args.into_iter();
    let command = match it.next().as_deref() {
        Some("serve") => "serve",
        Some("doctor") => "doctor",
        Some("list-audio") => "list-audio",
        Some("version") => "version",
        other => return Err(format!("unknown command: {other:?}")),
    };
    let mut a = Args {
        command,
        host: "127.0.0.1".into(),
        advertise_host: None,
        qr_file: None,
        no_qr: false,
        port: 8765,
        token: None,
        cert: None,
        key: None,
        html: None,
        list_audio: false,
        uinput: false,
        x11: false,
        virtual_mic: false,
        system_audio: false,
        mic_out: None,
        speaker_in: None,
        speaker_rate: 48000,
        speaker_channels: 2,
        files_root: None,
        no_files: false,
        doctor_json: false,
        no_input: false,
    };
    let mut positional: Vec<String> = Vec::new();
    let rest: Vec<String> = it.collect();
    let mut i = 0usize;
    while i < rest.len() {
        let arg = &rest[i];
        macro_rules! value {
            ($field:ident) => {{
                i += 1;
                let Some(v) = rest.get(i) else {
                    return Err(format!("missing value for {arg}"));
                };
                a.$field = Some(v.clone());
            }};
        }
        match arg.as_str() {
            "--host" => {
                i += 1;
                a.host = rest.get(i).ok_or("missing value for --host")?.clone();
            }
            "--advertise-host" => {
                value!(advertise_host);
            }
            "--qr-file" => {
                value!(qr_file);
            }
            "--no-qr" => a.no_qr = true,
            "--port" => {
                i += 1;
                a.port = rest
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .ok_or("invalid --port")?;
            }
            "--token" => {
                value!(token);
            }
            "--cert" => {
                value!(cert);
            }
            "--key" => {
                value!(key);
            }
            "--html" => {
                value!(html);
            }
            "--list-audio" => a.list_audio = true,
            "--uinput" => a.uinput = true,
            "--x11" => a.x11 = true,
            "--virtual-mic" => a.virtual_mic = true,
            "--system-audio" => a.system_audio = true,
            "--mic-out" => {
                value!(mic_out);
            }
            "--speaker-in" => {
                value!(speaker_in);
            }
            "--speaker-rate" => {
                i += 1;
                a.speaker_rate = rest
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| (8000..=192_000).contains(v))
                    .ok_or("invalid --speaker-rate")?;
            }
            "--speaker-channels" => {
                i += 1;
                a.speaker_channels = rest
                    .get(i)
                    .and_then(|v| v.parse().ok())
                    .filter(|&v| v == 1 || v == 2)
                    .ok_or("invalid --speaker-channels")?;
            }
            "--files-root" => {
                value!(files_root);
            }
            "--no-files" => a.no_files = true,
            "--no-input" => a.no_input = true,
            "--json" => a.doctor_json = true,
            "-h" | "--help" => {
                print!("{HELP}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("moob {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => {
                if other.starts_with("--") {
                    return Err(format!("unknown option: {other}"));
                }
                positional.push(other.to_string());
            }
        }
        i += 1;
    }
    let _ = &positional;
    Ok(a)
}

fn validate(a: &Args) -> Result<(), String> {
    if a.uinput && a.x11 {
        return Err("Choose either --uinput or --x11".into());
    }
    if a.virtual_mic && a.mic_out.is_some() {
        return Err("Choose --virtual-mic or --mic-out".into());
    }
    if a.system_audio && a.speaker_in.is_some() {
        return Err("Choose --system-audio or --speaker-in".into());
    }
    if (a.virtual_mic || a.system_audio) && cfg!(not(target_os = "linux")) {
        return Err("Virtual microphone/system monitor auto routing is Linux only".into());
    }
    if a.cert.is_some() != a.key.is_some() {
        return Err("Provide both --cert and --key".into());
    }
    if a.token.as_deref() == Some("") {
        return Err("Empty token is not allowed".into());
    }
    if a.no_files && a.files_root.is_some() {
        return Err("Choose either --files-root or --no-files, not both".into());
    }
    if let Some(root) = &a.files_root {
        let p = std::path::Path::new(root);
        let expanded = shellexpand(root);
        if !std::path::Path::new(&expanded).is_dir() {
            return Err(format!("--files-root is not an existing directory: {root}"));
        }
        let _ = p;
    }
    if cfg!(target_os = "linux")
        && !a.x11
        && !a.uinput
        && (std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some())
    {
        // Wayland needs uinput to reach native apps (mirrors v1 behavior)
    }
    Ok(())
}

fn shellexpand(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return format!("{}/{}", home.to_string_lossy(), rest);
        }
    }
    path.to_string()
}

fn build_config(a: Args) -> Config {
    let mut cfg = Config {
        host: a.host.clone(),
        port: a.port,
        advertise_host: a.advertise_host.clone(),
        qr_file: a.qr_file.clone(),
        no_qr: a.no_qr,
        token: a.token.clone(),
        resolved_token: String::new(),
        cert: a.cert.clone(),
        key: a.key.clone(),
        html: a.html.clone(),
        uinput: a.uinput
            || (cfg!(target_os = "linux")
                && !a.x11
                && (std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
                    || std::env::var_os("WAYLAND_DISPLAY").is_some())),
        x11: a.x11,
        virtual_mic: a.virtual_mic,
        system_audio: a.system_audio,
        mic_out: a.mic_out.clone(),
        speaker_in: a.speaker_in.clone(),
        speaker_rate: a.speaker_rate,
        speaker_channels: a.speaker_channels,
        files_enabled: !a.no_files,
        files_root: a.files_root.as_deref().map(shellexpand),
        list_audio: a.list_audio,
    };
    cfg.resolved_token = match a.token {
        Some(t) => t,
        None => Config::fresh_token(),
    };
    cfg
}

fn load_ui_bytes(config: &Config) -> Vec<u8> {
    if let Some(path) = &config.html {
        match std::fs::read(path) {
            Ok(data) => return data,
            Err(e) => {
                eprintln!("--html file not readable: {e}");
                std::process::exit(1);
            }
        }
    }
    UI_HTML.to_vec()
}

pub fn main() -> i32 {
    #[cfg(windows)]
    unsafe {
        crate::input::win::console_utf8();
    }
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("moob: {e}");
            eprintln!("Try 'moob --help' for usage.");
            return 2;
        }
    };
    let command = args.command;
    let args = match validate(&args) {
        Ok(()) => args,
        Err(e) => {
            eprintln!("moob: {e}");
            eprintln!("Try 'moob --help' for usage.");
            return 2;
        }
    };
    match command {
        "version" => {
            println!("moob {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "doctor" => {
            let doc = doctor::Doctor::new();
            if args.doctor_json {
                println!("{}", doc.to_json(None));
                0
            } else {
                println!("{}", doc.report(None));
                let checks = doc.run();
                if checks.iter().all(|c| c.ok()) {
                    0
                } else {
                    1
                }
            }
        }
        "list-audio" => {
            let cfg = build_config(args);
            match futures_list_audio(&cfg) {
                Ok(text) => {
                    println!("{text}");
                    0
                }
                Err(e) => {
                    println!("{e}");
                    1
                }
            }
        }
        _ => cmd_serve(args),
    }
}

fn futures_list_audio(cfg: &Config) -> Result<String, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(audio::list_audio(cfg))
}

fn cmd_serve(a: Args) -> i32 {
    let no_input = a.no_input;
    let config = build_config(a);
    if config.list_audio {
        return match futures_list_audio(&config) {
            Ok(text) => {
                println!("{text}");
                0
            }
            Err(e) => {
                println!("{e}");
                1
            }
        };
    }
    let choice = input::create_backend(config.uinput, config.x11);
    let report = doctor::startup_check(&config, Some(&choice));
    for line in &report.lines {
        println!("{line}");
    }
    if no_input && choice.backend.is_none() {
        println!("[WARN] --no-input: starting without an input backend (file manager only).");
    } else if report.critical || choice.backend.is_none() {
        println!("Run \"moob doctor\" for a full system check.");
        return 2;
    }

    let files_root = resolve_files_root(&config);
    let files_ui = if files_root.is_none() {
        Vec::new()
    } else {
        FILES_HTML.to_vec()
    };
    if config.files_enabled && files_root.is_none() {
        println!("[WARN] File manager disabled: the shared root does not exist.");
    }

    let tls = config.cert.is_some();
    println!(
        "Listening on {}://{}:{}",
        if tls { "wss" } else { "ws" },
        config.host,
        config.port
    );
    println!("Pairing token: {}", config.resolved_token);
    println!("Input backend: {}", choice.name);
    if let Some(root) = &files_root {
        println!("File manager root: {}", root.display());
    }
    pairing::print_pairing(&config, tls, &|l| println!("{l}"));
    pairing::open_firewall_hint(&config, &|l| println!("{l}"));
    if !tls && !matches!(config.host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        println!(
            "WARNING: unencrypted LAN connection. \
             Use only a trusted private network or configure TLS."
        );
    }

    let app = Arc::new(App {
        config: config.clone(),
        backend: choice.backend.clone(),
        backend_name: choice.name.clone(),
        ui: load_ui_bytes(&config),
        files_ui,
        files_root,
        audio: audio::Router::new(config.clone()),
        active: Mutex::new(None),
        printer: Arc::new(|line: &str| println!("{line}")),
    });

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime error: {e}");
            return 2;
        }
    };
    let code = rt.block_on(run_server(app.clone()));
    app.audio.cleanup();
    code
}

async fn run_server(app: Arc<App>) -> i32 {
    let config = &app.config;
    let addr = format!("{}:{}", config.host, config.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Cannot bind {addr}: {e}");
            return 2;
        }
    };
    let acceptor = match server::tls_acceptor(config) {
        Ok(Some(a)) => Some(a),
        Ok(None) => None,
        Err(e) => {
            eprintln!("TLS setup failed: {e}");
            return 2;
        }
    };
    #[cfg(not(feature = "tls"))]
    let _ = &acceptor;
    let shutdown = tokio::signal::ctrl_c();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => {
                return 0;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((tcp, peer)) => {
                        let app = app.clone();
                        #[cfg(feature = "tls")]
                        let acceptor = acceptor.clone();
                        tokio::spawn(async move {
                            #[cfg(feature = "tls")]
                            let stream = match acceptor {
                                Some(acceptor) => match acceptor.accept(tcp).await {
                                    Ok(tls) => server::http::HttpStream::Tls(Box::new(tls)),
                                    Err(_) => return,
                                },
                                None => server::http::HttpStream::Tcp(tcp),
                            };
                            #[cfg(not(feature = "tls"))]
                            let stream = server::http::HttpStream::Tcp(tcp);
                            server::serve_conn(app, HttpConn::new(stream), peer).await;
                        });
                    }
                    Err(_) => continue,
                }
            }
        }
    }
}
