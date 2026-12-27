#![allow(dead_code)]
//! Shared test harness: fake input backend + a real server on a random port.

use moob::audio::Router;
use moob::config::Config;
use moob::input::{InputBackend, KeyToken};
use moob::server::App;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Press(String, bool),
    Release(String),
    ButtonPress(u8),
    ButtonRelease(u8),
    Move(i32, i32),
    Scroll(i32, i32),
    Text(String),
}

#[derive(Default)]
pub struct FakeBackend {
    pub log: Mutex<Vec<Record>>,
}

impl FakeBackend {
    pub fn new() -> Arc<FakeBackend> {
        Arc::new(FakeBackend::default())
    }
    fn push(&self, rec: Record) {
        self.log.lock().unwrap().push(rec);
    }
}

impl InputBackend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn key(&self, code: &str) -> Result<KeyToken, String> {
        match code {
            "KeyA" | "ControlLeft" | "ShiftLeft" | "MetaLeft" | "KeyV" | "Enter" | "F5"
            | "MediaPlayPause" | "Numpad9" => Ok(KeyToken::TestKey(code.to_string())),
            other => Err(format!("Unsupported key on fake: {other}")),
        }
    }
    fn press(&self, token: &KeyToken, repeat: bool) -> Result<(), String> {
        if let KeyToken::TestKey(k) = token {
            self.push(Record::Press(k.clone(), repeat));
        }
        Ok(())
    }
    fn release(&self, token: &KeyToken) -> Result<(), String> {
        if let KeyToken::TestKey(k) = token {
            self.push(Record::Release(k.clone()));
        }
        Ok(())
    }
    fn press_button(&self, button: u8) -> Result<(), String> {
        self.push(Record::ButtonPress(button));
        Ok(())
    }
    fn release_button(&self, button: u8) -> Result<(), String> {
        self.push(Record::ButtonRelease(button));
        Ok(())
    }
    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.push(Record::Move(dx, dy));
        Ok(())
    }
    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.push(Record::Scroll(dx, dy));
        Ok(())
    }
    fn type_text(&self, text: &str) -> Result<(), String> {
        self.push(Record::Text(text.to_string()));
        Ok(())
    }
}

pub fn build_app(
    backend: Arc<dyn InputBackend>,
    files_root: Option<std::path::PathBuf>,
) -> Arc<App> {
    let config = Config {
        host: "127.0.0.1".into(),
        port: 0,
        resolved_token: "testtoken123".into(),
        files_root: files_root.as_ref().map(|p| p.display().to_string()),
        ..Config::default()
    };
    let files_ui = if files_root.is_some() {
        moob::server_embedded_files_ui()
    } else {
        Vec::new()
    };
    Arc::new(App {
        backend_name: "fake".into(),
        backend: Some(backend),
        ui: b"<html>moob</html>".to_vec(),
        files_ui,
        files_root,
        audio: Router::new(config.clone()),
        active: Mutex::new(None),
        config,
        printer: Arc::new(|_| {}),
    })
}

/// Run the receiver on an ephemeral port; returns (addr, app).
pub async fn start_server(
    backend: Arc<dyn InputBackend>,
    files_root: Option<std::path::PathBuf>,
) -> (std::net::SocketAddr, Arc<App>) {
    let app = build_app(backend, files_root);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app2 = app.clone();
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((tcp, peer)) => {
                    let app = app2.clone();
                    tokio::spawn(async move {
                        moob::server::serve_conn(
                            app,
                            moob::server::http::HttpConn::new(moob::server::http::HttpStream::Tcp(
                                tcp,
                            )),
                            peer,
                        )
                        .await;
                    });
                }
                Err(_) => return,
            }
        }
    });
    (addr, app)
}

// ---- minimal async WebSocket client ----------------------------------------

pub struct WsClient {
    pub stream: tokio::net::TcpStream,
}

impl WsClient {
    pub async fn connect(
        addr: std::net::SocketAddr,
        token: &str,
        role: &str,
        client_id: Option<&str>,
    ) -> WsClient {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        stream
            .write_all(
                format!(
                    "GET / HTTP/1.1\r\nHost: {addr}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                     Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut buf = vec![0u8; 4096];
        let mut total = 0;
        loop {
            let n = stream.read(&mut buf[total..]).await.unwrap();
            total += n;
            if buf[..total].windows(4).any(|w| w == b"\r\n\r\n") {
                assert!(buf.starts_with(b"HTTP/1.1 101"));
                break;
            }
        }
        let auth = serde_json::json!({"type": "auth", "version": 1, "token": token, "role": role});
        let mut auth = auth;
        if let Some(id) = client_id {
            auth["client_id"] = serde_json::json!(id);
        }
        Self::send_json(&mut stream, &auth).await;
        WsClient { stream }
    }

    fn mask_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = [0xAAu8, 0xBB, 0xCC, 0xDD];
        let mut out = Vec::with_capacity(payload.len() + 14);
        out.push(0x80 | opcode);
        let len = payload.len();
        if len < 126 {
            out.push(0x80 | len as u8);
        } else if len <= 0xFFFF {
            out.push(0x80 | 126);
            out.extend((len as u16).to_be_bytes());
        } else {
            out.push(0x80 | 127);
            out.extend((len as u64).to_be_bytes());
        }
        out.extend(mask);
        for (i, b) in payload.iter().enumerate() {
            out.push(b ^ mask[i & 3]);
        }
        out
    }

    pub async fn send_json(stream: &mut tokio::net::TcpStream, v: &serde_json::Value) {
        use tokio::io::AsyncWriteExt;
        let frame = Self::mask_frame(0x1, v.to_string().as_bytes());
        stream.write_all(&frame).await.unwrap();
    }

    pub async fn send_binary(stream: &mut tokio::net::TcpStream, data: &[u8]) {
        use tokio::io::AsyncWriteExt;
        let frame = Self::mask_frame(0x2, data);
        stream.write_all(&frame).await.unwrap();
    }

    pub async fn recv_raw(stream: &mut tokio::net::TcpStream) -> (u8, Vec<u8>) {
        use tokio::io::AsyncReadExt;
        async fn exact(s: &mut tokio::net::TcpStream, n: usize, buf: &mut Vec<u8>) {
            let mut tmp = vec![0u8; n];
            let mut got = 0;
            while got < n {
                let r = s.read(&mut tmp[got..]).await.unwrap();
                assert!(r > 0, "eof");
                got += r;
            }
            buf.extend_from_slice(&tmp);
        }
        let mut buf = Vec::new();
        exact(stream, 2, &mut buf).await;
        let opcode = buf[0] & 0x0F;
        let masked = false; // server frames are unmasked
        let _ = masked;
        let len = buf[1] & 0x7F;
        let payload_len = match len {
            126 => {
                exact(stream, 2, &mut buf).await;
                let b = &buf[2..4];
                u16::from_be_bytes([b[0], b[1]]) as usize
            }
            127 => {
                exact(stream, 8, &mut buf).await;
                let b = &buf[2..10];
                (u64::from_be_bytes(b.try_into().unwrap()) & 0xFFFF_FFFF) as usize
            }
            small => small as usize,
        };
        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            let mut got = 0;
            while got < payload_len {
                let r = stream.read(&mut payload[got..]).await.unwrap();
                assert!(r > 0, "eof");
                got += r;
            }
        }
        (opcode, payload)
    }

    /// Receive the next JSON message, skipping pings/pongs and binary frames.
    pub async fn recv_json(stream: &mut tokio::net::TcpStream) -> serde_json::Value {
        for _ in 0..64 {
            let (op, payload) = Self::recv_raw(stream).await;
            match op {
                0x1 => return serde_json::from_slice(&payload).unwrap(),
                0x2 => continue, // audio frame
                0x9 | 0xA => continue,
                0x8 => panic!("closed: {:?}", payload),
                _ => continue,
            }
        }
        panic!("no text frame arrived");
    }

    pub async fn recv_json_wait(
        stream: &mut tokio::net::TcpStream,
        wait_type: &str,
        tries: usize,
    ) -> serde_json::Value {
        for _ in 0..tries {
            let (op, payload) = Self::recv_raw(stream).await;
            if op == 0x1 {
                let v: serde_json::Value = serde_json::from_slice(&payload).unwrap();
                if v["type"] == wait_type {
                    return v;
                }
            }
        }
        panic!("no {wait_type} message");
    }
}

pub fn tmp_root(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("moob-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
