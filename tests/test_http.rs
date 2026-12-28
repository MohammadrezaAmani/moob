//! HTTP-level tests: UI paths, auth, Range handling, headers, streaming.

mod common;

use common::{start_server, FakeBackend};
use std::io::Read;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn http_get(addr: std::net::SocketAddr, raw: &str) -> (u16, String, Vec<u8>) {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(raw.as_bytes()).await.unwrap();
    // read the head
    let mut head = Vec::new();
    loop {
        let mut b = [0u8; 1];
        let n = s.read(&mut b).await.unwrap();
        assert!(n > 0, "eof before head end");
        head.push(b[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
        assert!(head.len() < 32 * 1024, "head too large");
    }
    let head_text = String::from_utf8_lossy(&head).to_string();
    let status: u16 = head_text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // content-length aware body read (no infinite wait on keep-alive)
    let content_length: Option<usize> = head_text
        .to_ascii_lowercase()
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse().ok());
    let mut body = Vec::new();
    match content_length {
        Some(len) => {
            body.resize(len, 0);
            s.read_exact(&mut body).await.unwrap();
        }
        None => {
            s.read_to_end(&mut body).await.unwrap();
        }
    }
    (status, head_text, body)
}

#[tokio::test]
async fn ui_paths_and_404() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("ui");
    let (addr, _) = start_server(backend, Some(root)).await;
    let base = format!("http://{addr}");

    for path in ["/", "/moob.html", "/keyboard-remote.html", "/files.html"] {
        let (status, head, body) = http_get(
            addr,
            &format!("GET {path} HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
        )
        .await;
        assert_eq!(status, 200, "path {path}");
        assert!(head.contains("Content-Type: text/html"));
        assert!(head.contains("X-Content-Type-Options: nosniff"));
        assert!(!body.is_empty(), "UI bytes for {path}");
    }
    let (status, _, _) = http_get(
        addr,
        &format!("GET /nope HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn files_disabled_returns_404_and_404_api() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, None).await;
    let base = format!("http://{addr}");
    let (status, _, _) = http_get(
        addr,
        &format!("GET /files.html HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 404);
    let (status, _, body) = http_get(
        addr,
        &format!("GET /api/files/list?token=testtoken123 HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 404);
    assert!(String::from_utf8_lossy(&body).contains("File manager is disabled"));
}

#[tokio::test]
async fn api_requires_token() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("auth");
    std::fs::write(root.join("f.txt"), "x").unwrap();
    let (addr, _) = start_server(backend, Some(root)).await;
    let base = format!("http://{addr}");
    let (status, _, body) = http_get(
        addr,
        &format!("GET /api/files/list?path= HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 401);
    assert!(String::from_utf8_lossy(&body).contains("unauthorized"));

    // header token also works
    let (status, _, _) = http_get(
        addr,
        &format!("GET /api/files/list?path= HTTP/1.1\r\nHost: {base}\r\nX-Moob-Token: testtoken123\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn cors_lets_standalone_ui_reach_the_api() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("cors");
    std::fs::write(root.join("f.txt"), "x").unwrap();
    let (addr, _) = start_server(backend, Some(root)).await;
    let base = format!("http://{addr}");

    // preflight answers without a token and describes the contract
    let (status, head, body) = http_get(
        addr,
        &format!("OPTIONS /api/files/list HTTP/1.1\r\nHost: {base}\r\nOrigin: http://phone.local\r\nAccess-Control-Request-Method: GET\r\nAccess-Control-Request-Headers: x-moob-token\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 204);
    assert!(head.contains("Access-Control-Allow-Origin: *"));
    assert!(head.contains("X-Moob-Token"));
    assert!(head.contains("Range"));
    assert!(body.is_empty());

    // every real reply carries CORS, including auth failures
    let (status, head, _) = http_get(
        addr,
        &format!("GET /api/files/list?path= HTTP/1.1\r\nHost: {base}\r\nOrigin: http://phone.local\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 401);
    assert!(head.contains("Access-Control-Allow-Origin: *"));

    let (status, head, _) = http_get(
        addr,
        &format!("GET /api/files/list?token=testtoken123&path= HTTP/1.1\r\nHost: {base}\r\nOrigin: http://phone.local\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(head.contains("Access-Control-Allow-Origin: *"));
    assert!(head.contains("Access-Control-Expose-Headers: Content-Length, Content-Range"));
}

#[tokio::test]
async fn download_ranges() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("range");
    std::fs::write(root.join("f.txt"), b"hello world\n").unwrap();
    let (addr, _) = start_server(backend, Some(root.clone())).await;
    let base = format!("http://{addr}");

    // full download
    let (status, head, body) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtoken123&path=f.txt HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body, b"hello world\n");
    assert!(head.contains("Content-Length: 12"));
    assert!(head.contains("Accept-Ranges: bytes"));
    assert!(head.contains("application/octet-stream"));

    // single range
    let (status, head, body) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtokoken123&path=f.txt HTTP/1.1\r\nRange: bytes=0-4\r\nHost: {base}\r\nConnection: close\r\n\r\n")
            .replace("testtokoken123", "testtoken123"),
    )
    .await;
    assert_eq!(status, 206);
    assert_eq!(body, b"hello");
    assert!(head.contains("Content-Range: bytes 0-4/12"));

    // suffix range
    let (status, _, body) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtoken123&path=f.txt HTTP/1.1\r\nRange: bytes=-5\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 206);
    assert_eq!(body, b"orld\n");

    // unsatisfiable
    let (status, head, _) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtoken123&path=f.txt HTTP/1.1\r\nRange: bytes=999-\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 416);
    assert!(head.contains("bytes */12"));

    // inline preview of html is forced to text/plain (XSS guard)
    std::fs::write(root.join("evil.html"), "<script>alert(1)</script>").unwrap();
    let (_, head, _) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtoken123&path=evil.html&inline=1 HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(head.contains("text/plain"), "html forced to text/plain");
    assert!(head.contains("Content-Disposition: inline"));

    // binary-ish preview type guessing
    std::fs::write(root.join("pic.png"), vec![0u8; 16]).unwrap();
    let (_, head, _) = http_get(
        addr,
        &format!("GET /api/files/download?token=testtoken123&path=pic.png&inline=1 HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(head.contains("image/png"));
}

#[tokio::test]
async fn zip_endpoint_streams_archive() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("ziphttp");
    std::fs::create_dir(root.join("z")).unwrap();
    std::fs::write(root.join("z/file.bin"), vec![1u8; 5000]).unwrap();
    let (addr, _) = start_server(backend, Some(root)).await;
    let base = format!("http://{addr}");
    let (status, head, body) = http_get(
        addr,
        &format!("GET /api/files/zip?token=testtoken123&path=z HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(head.contains("application/zip"));
    assert!(head.contains("filename*=UTF-8''z.zip"));
    assert!(body.starts_with(b"PK"));
    assert!(body.starts_with(b"PK"), "zip starts with PK");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&body)).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.to_string()).collect();
    assert_eq!(
        names,
        vec!["z/file.bin".to_string()],
        "names: {names:?} body len {}",
        body.len()
    );
    let mut content = Vec::new();
    zip.by_name("z/file.bin")
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, vec![1u8; 5000]);
}

#[tokio::test]
async fn keepalive_serves_two_requests_on_one_socket() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("keep");
    std::fs::write(root.join("f.txt"), "keep-alive body").unwrap();
    let (addr, _) = start_server(backend, Some(root)).await;
    let base = format!("http://{addr}");
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("GET / HTTP/1.1\r\nHost: {base}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = vec![0u8; 4096];
    let n = s.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    // second request on the same connection
    s.write_all(
        format!("GET /moob.html HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let n = s.read(&mut buf).await.unwrap();
    assert!(n > 0, "second response arrived");
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn head_request_returns_headers_only() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, Some(common::tmp_root("head"))).await;
    let base = format!("http://{addr}");
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("HEAD / HTTP/1.1\r\nHost: {base}\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf);
    assert!(text.starts_with("HTTP/1.1 200"));
    let body_at = text.find("\r\n\r\n").unwrap();
    assert_eq!(buf.len(), body_at + 4, "no body bytes after HEAD");
}
