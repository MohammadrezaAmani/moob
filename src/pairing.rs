//! Pairing: LAN address discovery, pairing URL, terminal QR and PNG output.
//!
//! The QR encodes `http(s)://HOST:PORT/#endpoint=ws(s)://HOST:PORT&token=…`
//! which the bundled web UI auto-imports from the URL fragment.

use crate::config::Config;
use qrcode::{EcLevel, QrCode};

/// Best host for the pairing URL (no packet is actually sent for the probe).
pub fn advertised_host(config: &Config) -> String {
    if let Some(h) = &config.advertise_host {
        return h.clone();
    }
    if config.host != "0.0.0.0" && config.host != "::" {
        return config.host.clone();
    }
    match std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect(if s.local_addr()?.is_ipv6() {
            "[2001:db8::1]:9"
        } else {
            "192.0.2.1:9"
        })?;
        s.local_addr()
    }) {
        Ok(addr) => addr.ip().to_string(),
        Err(_) => hostname(),
    }
}

pub fn hostname() -> String {
    #[cfg(unix)]
    unsafe {
        let mut buf = [0u8; 256];
        if libc::gethostname(buf.as_mut_ptr() as _, buf.len()) == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            if let Ok(s) = std::str::from_utf8(&buf[..end]) {
                return s.to_string();
            }
        }
        "localhost".into()
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".into())
    }
}

pub fn pairing_url(config: &Config, tls: bool) -> String {
    let mut host = advertised_host(config);
    if host.contains(':') && !host.starts_with('[') && host.parse::<std::net::Ipv6Addr>().is_ok() {
        host = format!("[{host}]");
    }
    let default = if tls { 443 } else { 80 };
    let netloc = if config.port == default {
        host
    } else {
        format!("{host}:{}", config.port)
    };
    let server = format!("{}://{netloc}", if tls { "wss" } else { "ws" });
    let origin = format!("{}://{netloc}/", if tls { "https" } else { "http" });
    format!("{origin}#endpoint={server}&token={}", config.resolved_token)
}

/// ASCII QR using half-block characters (inverted: dark modules as blanks).
fn terminal_qr(url: &str, quiet: usize) -> Option<String> {
    let code = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::M).ok()?;
    let n = code.width();
    let size = n + 2 * quiet;
    let dark = |x: i64, y: i64| -> bool {
        let mx = x - quiet as i64;
        let my = y - quiet as i64;
        mx >= 0
            && my >= 0
            && (mx as usize) < n
            && (my as usize) < n
            && code[(my as usize, mx as usize)] == qrcode::Color::Dark
    };
    let mut out = String::new();
    let mut y = 0usize;
    while y < size {
        for x in 0..size {
            let top = dark(x as i64, y as i64);
            let bot = if y + 1 < size {
                dark(x as i64, y as i64 + 1)
            } else {
                false
            };
            let ch = match (top, bot) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

/// Minimal grayscale PNG writer (no image crates needed).
fn write_png(path: &str, pixels: &[u8], size: usize, scale: usize) -> std::io::Result<()> {
    use std::io::Write;
    let dim = size * scale;
    let mut raw = Vec::with_capacity(dim * (dim + 1));
    for _ in 0..dim {
        raw.push(0u8); // filter type None
        raw.extend(vec![0xFFu8; dim]); // white background
    }
    // fill rows (white background, dark modules black)
    for py in 0..dim {
        let row_off = py * (dim + 1) + 1;
        let gx = py / scale;
        for px in 0..dim {
            let gy = px / scale;
            if pixels[gx * size + gy] == 1 {
                raw[row_off + px] = 0x00;
            }
        }
    }
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    zlib.write_all(&raw)?;
    let idat = zlib.finish()?;

    let mut png: Vec<u8> = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut chunk = |tag: &[u8; 4], data: &[u8]| {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        png.extend_from_slice(tag);
        png.extend_from_slice(data);
        let mut crc = crc32fast::Hasher::new();
        crc.update(tag);
        crc.update(data);
        png.extend_from_slice(&crc.finalize().to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(dim as u32).to_be_bytes());
    ihdr.extend_from_slice(&(dim as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", b"");
    std::fs::write(path, png)
}

/// Print the pairing link (+ QR). Returns the URL.
pub fn print_pairing(config: &Config, tls: bool, printer: &dyn Fn(&str)) -> String {
    let url = pairing_url(config, tls);
    printer(&format!("Pairing link (private): {url}"));
    if !config.no_qr {
        if let Some(qr) = terminal_qr(&url, 4) {
            for line in qr.lines() {
                printer(line);
            }
        }
        if let Some(file) = &config.qr_file {
            if let Ok(code) = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::M) {
                let n = code.width() + 8;
                let mut pixels = vec![0u8; n * n];
                for y in 0..code.width() {
                    for x in 0..code.width() {
                        if code[(y, x)] == qrcode::Color::Dark {
                            pixels[(y + 4) * n + (x + 4)] = 1;
                        }
                    }
                }
                match write_png(file, &pixels, n, 8) {
                    Ok(()) => printer(&format!("Private QR image saved: {file}")),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        printer(&format!("Not overwriting existing QR file: {file}"))
                    }
                    Err(e) => printer(&format!("QR image failed: {e}")),
                }
            }
        }
    }
    url
}

pub fn open_firewall_hint(config: &Config, printer: &dyn Fn(&str)) {
    if cfg!(unix) && (config.host == "0.0.0.0" || config.host == "::") {
        printer("[INFO] If your phone cannot connect, open the port in the firewall:");
        printer(&format!(
            "       sudo firewall-cmd --add-port={}/tcp   # Fedora, temporary",
            config.port
        ));
        printer(&format!(
            "       sudo firewall-cmd --permanent --add-port={}/tcp",
            config.port
        ));
        printer(&format!(
            "       # Debian/Ubuntu: sudo ufw allow {}/tcp",
            config.port
        ));
    }
}
