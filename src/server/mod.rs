//! The receiver server: owns shared state, routes HTTP requests (UI + file
//! manager API) and upgrades WebSocket connections on the same port.

pub mod http;
pub mod ws;

use crate::session;

use crate::audio;
use crate::config::Config;
use crate::files;
use crate::input::InputBackend;
use http::{HttpConn, HttpReply, ReplyBody, ReqHead};
use serde_json::json;
use std::sync::{Arc, Mutex};

pub const UI_PATHS: &[&str] = &[
    "/",
    "/moob.html",
    "/keyboard-remote.html",
    "/peripheral-remote.html",
    "/peripheral-remote-v3.html",
];
pub const FILES_UI_PATHS: &[&str] = &["/files", "/files/", "/files.html"];
pub const FILES_API_PREFIX: &str = "/api/files/";

pub struct App {
    pub config: Config,
    pub backend: Option<Arc<dyn InputBackend>>,
    pub backend_name: String,
    pub ui: Vec<u8>,
    pub files_ui: Vec<u8>,
    pub files_root: Option<std::path::PathBuf>,
    pub audio: audio::Router,
    pub active: Mutex<Option<Active>>,
    pub printer: Arc<dyn Fn(&str) + Send + Sync>,
}

pub struct Active {
    pub client_id: Option<String>,
    pub out: tokio::sync::mpsc::Sender<ws::WsOut>,
    pub done: Arc<tokio::sync::Notify>,
}

/// Constant-time comparison (replacement for hmac.compare_digest).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut acc = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        acc |= x ^ y;
    }
    acc == 0
}

pub fn os_name() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        other => other,
    }
}

const CORS_HEADERS: &[(&str, &str)] = &[
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS"),
    ("Access-Control-Allow-Headers", "X-Moob-Token, Range"),
    (
        "Access-Control-Expose-Headers",
        "Content-Length, Content-Range, Content-Disposition, Accept-Ranges",
    ),
    ("Access-Control-Max-Age", "86400"),
];

fn add_cors(reply: &mut HttpReply) {
    for (k, v) in CORS_HEADERS {
        reply.headers.push((k.to_string(), v.to_string()));
    }
}

fn with_cors(mut reply: HttpReply) -> HttpReply {
    add_cors(&mut reply);
    reply
}

fn cors_preflight() -> HttpReply {
    HttpReply {
        status: 204,
        reason: "No Content",
        headers: CORS_HEADERS
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        body: ReplyBody::Full(Vec::new()),
    }
}

pub enum ServeAction {
    Reply(HttpReply),
    Upgrade { client_key: String },
}

pub async fn http_route(app: &App, req: &ReqHead) -> ServeAction {
    // v1: any path with a websocket Upgrade header goes to the WS handler
    if req
        .header("upgrade")
        .map(|v| v.to_ascii_lowercase().contains("websocket"))
        .unwrap_or(false)
    {
        if let Some(key) = req.header("sec-websocket-key") {
            return ServeAction::Upgrade {
                client_key: key.to_string(),
            };
        }
    }
    let path = req.path.as_str();
    if let Some(action) = path.strip_prefix(FILES_API_PREFIX) {
        // One funnel for the whole files API: CORS + auth + dispatch. The
        // CORS headers let the standalone files.html (shipped as a release
        // artifact, opened from disk or another origin) reach this receiver;
        // the pairing token still guards every non-preflight request.
        return ServeAction::Reply(files_api(app, req, action).await);
    }
    if FILES_UI_PATHS.contains(&path) {
        if app.files_root.is_none() {
            return ServeAction::Reply(HttpReply::not_found());
        }
        return ServeAction::Reply(HttpReply::ui(app.files_ui.clone()));
    }
    if UI_PATHS.contains(&path) {
        return ServeAction::Reply(HttpReply::ui(app.ui.clone()));
    }
    ServeAction::Reply(HttpReply::not_found())
}

async fn files_api(app: &App, req: &ReqHead, action: &str) -> HttpReply {
    if req.method.eq_ignore_ascii_case("options") {
        return cors_preflight();
    }
    let Some(root) = app.files_root.clone() else {
        return with_cors(HttpReply::json(
            404,
            json!({"error": "File manager is disabled"}),
        ));
    };
    let supplied = req
        .query_param("token")
        .or_else(|| req.header("x-moob-token"));
    let authorized = supplied
        .map(|t| ct_eq(t.as_bytes(), app.config.resolved_token.as_bytes()))
        .unwrap_or(false);
    if !authorized {
        return with_cors(HttpReply::json(401, json!({"error": "unauthorized"})));
    }
    let q = |name: &str| {
        req.query_param(name)
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    let range = req.header("range").map(|s| s.to_string());
    let err = |e: String| HttpReply::json(400, json!({"error": e}));
    let reply = match action {
        "list" => match files::list_dir(&root, &q("path"), &q("sort"), &q("dir")).await {
            Ok(v) => HttpReply::json(200, v),
            Err(e) => err(e.0),
        },
        "read" => {
            let enc = q("encoding");
            let enc = match enc.as_str() {
                "" => None,
                "utf-8" | "utf8" => Some("utf-8"),
                "cp1256" | "windows-1256" => Some("cp1256"),
                "cp1252" | "windows-1252" => Some("cp1252"),
                "latin-1" | "latin1" => Some("latin-1"),
                _ => Some("utf-8"),
            };
            match files::read_text(&root, &q("path"), files::MAX_TEXT_BYTES, enc).await {
                Ok(v) => HttpReply::json(200, v),
                Err(e) => err(e.0),
            }
        }
        "size" => {
            match files::search::dir_size(&root, &q("path"), files::SEARCH_TIMEOUT, 0).await {
                Ok(v) => HttpReply::json(200, v),
                Err(e) => err(e.0),
            }
        }
        "search-name" => {
            match files::search::search_name(&root, &q("path"), &q("q"), q("glob") == "1", 500)
                .await
            {
                Ok(v) => HttpReply::json(200, v),
                Err(e) => err(e.0),
            }
        }
        "search-content" => {
            match files::search::search_content(
                &root,
                &q("path"),
                &q("q"),
                q("regex") == "1",
                q("case") == "1",
                &q("include"),
                300,
                files::MAX_TEXT_BYTES as u64,
            )
            .await
            {
                Ok(v) => HttpReply::json(200, v),
                Err(e) => err(e.0),
            }
        }
        "download" => match download_reply(&root, &q("path"), &q("inline"), range).await {
            Ok(reply) => reply,
            Err(e) => err(e),
        },
        "zip" => zip_reply(&root, &q("paths"), &q("path")),
        other => HttpReply::json(404, json!({"error": format!("unknown endpoint: {other}")})),
    };
    with_cors(reply)
}

async fn download_reply(
    root: &std::path::Path,
    rel: &str,
    inline: &str,
    range: Option<String>,
) -> Result<HttpReply, String> {
    let target = files::resolve(root, Some(rel), true).map_err(|e| e.0)?;
    if !target.is_file() {
        return Err("Not a regular file".into());
    }
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|e| e.to_string())?;
    let size = meta.len();
    let inline = inline == "1";
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let mut start = 0u64;
    let mut end = size.saturating_sub(1);
    let mut status = 200u16;
    let mut extra: Vec<(String, String)> = Vec::new();
    if let Some(rng) = range {
        match parse_range(&rng, size) {
            RangeParse::Invalid => {
                return Ok(HttpReply {
                    status: 416,
                    reason: "Range Not Satisfiable",
                    headers: vec![("Content-Range".into(), format!("bytes */{size}"))],
                    body: ReplyBody::Full(Vec::new()),
                });
            }
            RangeParse::Some((s, e)) => {
                start = s;
                end = e;
                status = 206;
                extra.push((
                    "Content-Range".into(),
                    format!("bytes {start}-{end}/{size}"),
                ));
            }
            RangeParse::Ignore => {}
        }
    }
    let ctype = if inline {
        inline_type(&name)
    } else {
        "application/octet-stream".to_string()
    };
    let disposition = if inline { "inline" } else { "attachment" };
    let len = if size == 0 { 0 } else { end - start + 1 };
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(8);
    tokio::task::spawn_blocking(move || {
        let chunks = match files::file_chunks(&target, start, end) {
            Ok(it) => it,
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        };
        for chunk in chunks {
            if tx.blocking_send(chunk).is_err() {
                return;
            }
        }
    });
    let mut headers = vec![
        ("Content-Type".into(), ctype),
        ("Content-Length".into(), len.to_string()),
        (
            "Content-Disposition".into(),
            format!(
                "{disposition}; filename*=UTF-8''{}",
                percent_encode_path(&name)
            ),
        ),
        ("Accept-Ranges".into(), "bytes".into()),
        ("Cache-Control".into(), "no-store".into()),
        ("X-Content-Type-Options".into(), "nosniff".into()),
        ("Connection".into(), "close".into()),
    ];
    headers.extend(extra);
    Ok(HttpReply {
        status,
        reason: http::reason_of(status),
        headers,
        body: ReplyBody::Stream(rx),
    })
}

fn zip_reply(root: &std::path::Path, paths: &str, rel: &str) -> HttpReply {
    let rels: Option<Vec<String>> = if paths.is_empty() {
        None
    } else {
        Some(
            paths
                .split('|')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect(),
        )
    };
    let rel_arg = if rels.is_none() {
        Some(rel.to_string())
    } else {
        None
    };
    let spec = files::zipstream::ZipSpec {
        root: root.to_path_buf(),
        rels,
        rel: rel_arg,
    };
    match files::zipstream::zip_stream(spec) {
        Ok((rx, zipname)) => {
            let headers = vec![
                ("Content-Type".into(), "application/zip".into()),
                (
                    "Content-Disposition".into(),
                    format!(
                        "attachment; filename*=UTF-8''{}",
                        percent_encode_path(&zipname)
                    ),
                ),
                ("Cache-Control".into(), "no-store".into()),
                ("X-Content-Type-Options".into(), "nosniff".into()),
                ("Connection".into(), "close".into()),
            ];
            HttpReply {
                status: 200,
                reason: "OK",
                headers,
                body: ReplyBody::Stream(rx),
            }
        }
        Err(e) => HttpReply::json(400, json!({"error": e.0})),
    }
}

enum RangeParse {
    Some((u64, u64)),
    Ignore,
    Invalid,
}

fn parse_range(value: &str, size: u64) -> RangeParse {
    let v = value.trim();
    let Some(rest) = v.strip_prefix("bytes=") else {
        return RangeParse::Ignore;
    };
    let Some((a, b)) = rest.split_once('-') else {
        return RangeParse::Ignore;
    };
    if a.is_empty() && b.is_empty() {
        return RangeParse::Ignore;
    }
    if a.is_empty() {
        let Ok(suffix) = b.parse::<u64>() else {
            return RangeParse::Invalid;
        };
        if suffix == 0 || size == 0 {
            return RangeParse::Invalid;
        }
        return RangeParse::Some((size.saturating_sub(suffix), size - 1));
    }
    let Ok(start) = a.parse::<u64>() else {
        return RangeParse::Ignore;
    };
    if start >= size {
        return RangeParse::Invalid;
    }
    let end = if b.is_empty() {
        size - 1
    } else {
        match b.parse::<u64>() {
            Ok(e) => e.min(size - 1),
            Err(_) => return RangeParse::Invalid,
        }
    };
    if start > end {
        return RangeParse::Invalid;
    }
    RangeParse::Some((start, end))
}

const FORCE_PLAIN: &[&str] = &["html", "htm", "shtml", "xhtml", "svg", "xml", "xht"];

fn inline_type(name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let ext = if name.contains('.') {
        ext
    } else {
        String::new()
    };
    if FORCE_PLAIN.contains(&ext.as_str()) {
        return "text/plain; charset=utf-8".into();
    }
    if let Some(g) = mime_for_ext(&ext) {
        if g.starts_with("image/")
            || g.starts_with("video/")
            || g.starts_with("audio/")
            || g == "application/pdf"
        {
            return g;
        }
        if g.starts_with("text/") {
            return format!("{g}; charset=utf-8");
        }
    }
    "application/octet-stream".into()
}

fn mime_for_ext(ext: &str) -> Option<String> {
    Some(
        match ext {
            "txt" | "text" | "log" | "ini" | "cfg" | "conf" | "csv" | "tsv" | "env" => "text/plain",
            "md" | "markdown" => "text/markdown",
            "json" => "application/json",
            "xml" => "text/xml",
            "css" => "text/css",
            "js" | "mjs" => "text/javascript",
            "py" | "rs" | "go" | "c" | "h" | "cpp" | "java" | "sh" | "bash" | "zsh" | "yml"
            | "yaml" | "toml" | "ts" => "text/plain",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "bmp" => "image/bmp",
            "avif" => "image/avif",
            "heic" => "image/heic",
            "svg" => "image/svg+xml",
            "ico" => "image/x-icon",
            "mp3" => "audio/mpeg",
            "m4a" => "audio/mp4",
            "aac" => "audio/aac",
            "ogg" | "opus" => "audio/ogg",
            "flac" => "audio/flac",
            "wav" => "audio/wav",
            "mp4" | "m4v" => "video/mp4",
            "webm" => "video/webm",
            "mkv" => "video/x-matroska",
            "mov" => "video/quicktime",
            "avi" => "video/x-msvideo",
            "pdf" => "application/pdf",
            "zip" => "application/zip",
            "gz" => "application/gzip",
            "tar" => "application/x-tar",
            _ => return None,
        }
        .to_string(),
    )
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'_'
                    | b'.'
                    | b'~'
                    | b'!'
                    | b'#'
                    | b'$'
                    | b'&'
                    | b'+'
                    | b'^'
                    | b'`'
                    | b'|'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
            );
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Serve one connection: HTTP loop until a WebSocket upgrade or close.
pub async fn serve_conn(app: Arc<App>, conn: HttpConn, peer: std::net::SocketAddr) {
    let mut conn = conn;
    loop {
        let req = match conn.read_head(http::KEEPALIVE_IDLE).await {
            Ok(Some(req)) => req,
            Ok(None) => return,
            Err(_) => return,
        };
        let head_only = req.method.eq_ignore_ascii_case("HEAD");
        match http_route(&app, &req).await {
            ServeAction::Reply(reply) => {
                match http::write_reply(&mut conn, &req, reply, head_only).await {
                    Err(_) => return,
                    Ok(should_close) => {
                        if should_close {
                            return;
                        }
                    }
                }
            }
            ServeAction::Upgrade { client_key } => {
                let (stream, leftover) = conn.into_parts();
                session::serve(app.clone(), stream, leftover, client_key, peer).await;
                return;
            }
        }
    }
}

/// Build the TLS acceptor from --cert/--key (None when TLS is off).
#[cfg(not(feature = "tls"))]
pub fn tls_acceptor(_config: &Config) -> Result<Option<std::sync::Arc<()>>, String> {
    unreachable!("TLS support is compiled out; rebuild with --features tls")
}

#[cfg(feature = "tls")]
pub fn tls_acceptor(config: &Config) -> Result<Option<tokio_rustls::TlsAcceptor>, String> {
    let Some(cert_path) = &config.cert else {
        return Ok(None);
    };
    let key_path = config.key.as_deref().ok_or("TLS key missing")?;
    let certs = rustls_pemfile::certs(&mut std::io::BufReader::new(
        std::fs::File::open(cert_path).map_err(|e| e.to_string())?,
    ))
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())?;
    let key = rustls_pemfile::private_key(&mut std::io::BufReader::new(
        std::fs::File::open(key_path).map_err(|e| e.to_string())?,
    ))
    .map_err(|e| e.to_string())?;
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let cfg = builder
        .with_no_client_auth()
        .with_single_cert(certs, key.ok_or("no private key found")?)
        .map_err(|e| e.to_string())?;
    Ok(Some(tokio_rustls::TlsAcceptor::from(Arc::new(cfg))))
}
