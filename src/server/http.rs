//! HTTP/1.1 layer: request parsing (keep-alive), response writing, streaming
//! bodies, TLS wrapping. Serves the embedded UI and the file manager API on
//! the same port as the WebSocket, exactly like the v1 receiver.

use std::collections::VecDeque;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const HEAD_LIMIT: usize = 64 * 1024;
pub const KEEPALIVE_IDLE: std::time::Duration = std::time::Duration::from_secs(75);

#[derive(Debug, Clone)]
pub struct ReqHead {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
}

impl ReqHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

pub enum HttpStream {
    Tcp(tokio::net::TcpStream),
    #[cfg(feature = "tls")]
    Tls(Box<tokio_rustls::server::TlsStream<tokio::net::TcpStream>>),
}

impl AsyncRead for HttpStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            HttpStream::Tcp(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "tls")]
            HttpStream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for HttpStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match &mut *self {
            HttpStream::Tcp(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "tls")]
            HttpStream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            HttpStream::Tcp(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(feature = "tls")]
            HttpStream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match &mut *self {
            HttpStream::Tcp(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "tls")]
            HttpStream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 3 <= bytes.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(qs: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        out.push((percent_decode(k), percent_decode(v)));
    }
    out
}

pub fn parse_head(raw: &[u8]) -> Option<ReqHead> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut lines = text.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split(' ');
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let version = parts.next().unwrap_or("HTTP/1.1");
    if !version.starts_with("HTTP/1.") {
        return None;
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_query(q)),
        None => (target, Vec::new()),
    };
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    Some(ReqHead {
        method,
        path,
        query,
        headers,
    })
}

/// Incremental reader that keeps unread bytes for pipelined requests.
pub struct HttpConn {
    pub stream: HttpStream,
    buf: VecDeque<u8>,
    eof: bool,
}

impl HttpConn {
    pub fn new(stream: HttpStream) -> Self {
        HttpConn {
            stream,
            buf: VecDeque::new(),
            eof: false,
        }
    }

    /// Read once; returns how many bytes were appended (0 on EOF).
    async fn fill_once(&mut self) -> std::io::Result<usize> {
        let mut chunk = [0u8; 8192];
        let n = self.stream.read(&mut chunk).await?;
        if n == 0 {
            self.eof = true;
        } else {
            self.buf.extend(chunk[..n].iter().copied());
        }
        Ok(n)
    }

    /// Read one request head; None on clean EOF before any byte.
    pub async fn read_head(
        &mut self,
        idle_timeout: std::time::Duration,
    ) -> std::io::Result<Option<ReqHead>> {
        // find \r\n\r\n in the buffered data, filling as needed
        let start = tokio::time::Instant::now();
        loop {
            if let Some(pos) = find_double_crlf(&self.buf) {
                let raw: Vec<u8> = self.buf.drain(..pos + 4).collect();
                if raw.len() > HEAD_LIMIT {
                    return Err(std::io::Error::other("request head too large"));
                }
                return parse_head(&raw)
                    .map(Some)
                    .ok_or_else(|| std::io::Error::other("malformed request"));
            }
            if self.buf.len() > HEAD_LIMIT {
                return Err(std::io::Error::other("request head too large"));
            }
            if self.eof {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Err(std::io::Error::other("truncated request"));
            }
            if start.elapsed() > idle_timeout {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "request timeout",
                ));
            }
            let n =
                tokio::time::timeout(std::time::Duration::from_millis(250), self.fill_once()).await;
            match n {
                Err(_) => continue, // re-check the timeout loop
                Ok(Err(e)) => return Err(e),
                Ok(Ok(0)) => {
                    if self.eof {
                        if self.buf.is_empty() {
                            return Ok(None);
                        }
                        return Err(std::io::Error::other("truncated request"));
                    }
                }
                Ok(Ok(_)) => {}
            }
        }
    }

    pub async fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.stream.write_all(data).await
    }

    pub async fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush().await
    }

    pub async fn shutdown(&mut self) -> std::io::Result<()> {
        self.stream.shutdown().await
    }

    /// Consume the connection, returning the raw stream plus any bytes read
    /// beyond the current request head (needed for WebSocket handoff).
    pub fn into_parts(self) -> (HttpStream, Vec<u8>) {
        let HttpConn {
            stream,
            buf,
            eof: _,
        } = self;
        (stream, buf.into_iter().collect())
    }
}

fn find_double_crlf(buf: &VecDeque<u8>) -> Option<usize> {
    let slices = buf.as_slices();
    // fast path: single contiguous slice
    if slices.1.is_empty() {
        return find_sub(slices.0);
    }
    // slower path: copy into a temp (rare: only around request boundaries)
    let flat: Vec<u8> = buf.iter().copied().collect();
    find_sub(&flat)
}

fn find_sub(hay: &[u8]) -> Option<usize> {
    hay.windows(4).position(|w| w == b"\r\n\r\n")
}

pub struct HttpReply {
    pub status: u16,
    pub reason: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: ReplyBody,
}

pub enum ReplyBody {
    Full(Vec<u8>),
    /// Streamed to the socket in chunks; connection closes afterwards.
    Stream(tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>),
}

impl HttpReply {
    pub fn json(status: u16, body: serde_json::Value) -> Self {
        HttpReply {
            status,
            reason: reason_of(status),
            headers: vec![
                (
                    "Content-Type".into(),
                    "application/json; charset=utf-8".into(),
                ),
                ("Cache-Control".into(), "no-store".into()),
                ("X-Content-Type-Options".into(), "nosniff".into()),
            ],
            body: ReplyBody::Full(body.to_string().into_bytes()),
        }
    }
    pub fn not_found() -> Self {
        HttpReply {
            status: 404,
            reason: "Not Found",
            headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())],
            body: ReplyBody::Full(b"Not found".to_vec()),
        }
    }
    pub fn ui(bytes: Vec<u8>) -> Self {
        HttpReply {
            status: 200,
            reason: "OK",
            headers: vec![
                ("Content-Type".into(), "text/html; charset=utf-8".into()),
                ("Cache-Control".into(), "no-store".into()),
                ("X-Content-Type-Options".into(), "nosniff".into()),
                ("Referrer-Policy".into(), "no-referrer".into()),
            ],
            body: ReplyBody::Full(bytes),
        }
    }
}

pub fn reason_of(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        101 => "Switching Protocols",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "OK",
    }
}

/// Write a reply (head + body); `head_only` suppresses the body for HEAD.
pub async fn write_reply(
    conn: &mut HttpConn,
    req: &ReqHead,
    reply: HttpReply,
    head_only: bool,
) -> std::io::Result<bool> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, reply.reason);
    let mut close = false;
    let mut have_len = false;
    for (k, v) in &reply.headers {
        if k.eq_ignore_ascii_case("connection") && v.eq_ignore_ascii_case("close") {
            close = true;
        }
        if k.eq_ignore_ascii_case("content-length") {
            have_len = true;
        }
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    match &reply.body {
        ReplyBody::Full(body) => {
            if !have_len {
                head.push_str(&format!("Content-Length: {}\r\n", body.len()));
            }
        }
        ReplyBody::Stream(_) => {
            close = true;
        }
    }
    let wants_close = req
        .header("connection")
        .map(|c| c.to_ascii_lowercase().contains("close"))
        .unwrap_or(false);
    close = close || wants_close;
    head.push_str(if close {
        "Connection: close\r\n"
    } else {
        "Connection: keep-alive\r\n"
    });
    head.push_str("\r\n");
    conn.write_all(head.as_bytes()).await?;
    match reply.body {
        ReplyBody::Full(body) => {
            if !head_only && !body.is_empty() {
                conn.write_all(&body).await?;
            }
            conn.flush().await?;
            Ok(close)
        }
        ReplyBody::Stream(mut rx) => {
            while let Some(chunk) = rx.recv().await {
                match chunk {
                    Ok(data) => conn.write_all(&data).await?,
                    Err(e) => {
                        // mid-stream failure: just cut the connection short
                        let _ = conn.shutdown().await;
                        return Err(e);
                    }
                }
                conn.flush().await?;
            }
            let _ = conn.shutdown().await;
            Ok(true)
        }
    }
}
