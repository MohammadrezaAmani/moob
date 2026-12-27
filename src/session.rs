//! One WebSocket session: authentication, event dispatch (keys/mouse/media/
//! text/mic/speaker), file manager mutations, chunked uploads — mirroring the
//! v1 receiver message-for-message.
#![allow(dead_code)]

use crate::input::{InputBackend, KeyToken};
use crate::server::ws::{self, Inbound, WsOut};
use crate::server::{http::HttpStream, Active, App};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

type MicStreamBox = Box<dyn crate::audio::MicStream>;

pub struct Session {
    app: Arc<App>,
    out: tokio::sync::mpsc::Sender<WsOut>,
    role: Role,
    keys: HashMap<String, KeyToken>,
    buttons: HashSet<u8>,
    mic: Option<MicStreamBox>,
    speaker_task: Option<tokio::task::JoinHandle<()>>,
    uploads: HashMap<u32, UploadState>,
    done: Arc<tokio::sync::Notify>,
}

#[derive(PartialEq, Clone, Copy)]
pub enum Role {
    Remote,
    Files,
}

struct UploadState {
    file: std::fs::File,
    part: PathBuf,
    final_path: PathBuf,
    received: u64,
    size: i64,
    last_ack: u64,
    error: Option<String>,
}

/// Reader that drains buffered handshake leftovers before hitting the socket.
struct PrefixReader<R> {
    buf: Vec<u8>,
    pos: usize,
    inner: R,
}

impl<R: AsyncRead + Unpin> AsyncRead for PrefixReader<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.pos < self.buf.len() {
            let n = (self.buf.len() - self.pos).min(buf.remaining());
            let pos = self.pos;
            buf.put_slice(&self.buf[pos..pos + n]);
            self.pos += n;
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

async fn send_json<W: AsyncWrite + Unpin>(w: &mut W, v: &Value) -> Result<(), std::io::Error> {
    w.write_all(&ws::encode_out(&WsOut::Text(v.to_string())))
        .await
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn app_print(app: &App, line: &str) {
    (app.printer)(line);
}

fn clear_active(app: &App, done: &Arc<tokio::sync::Notify>) {
    let mut guard = app.active.lock().unwrap();
    if let Some(a) = guard.as_ref() {
        if Arc::ptr_eq(&a.done, done) {
            *guard = None;
        }
    }
}

pub async fn serve(
    app: Arc<App>,
    stream: HttpStream,
    leftover: Vec<u8>,
    client_key: String,
    peer: std::net::SocketAddr,
) {
    let (r, w) = tokio::io::split(stream);
    let mut reader = PrefixReader {
        buf: leftover,
        pos: 0,
        inner: r,
    };
    let mut writer = w;

    if ws::write_handshake_response(&mut writer, &client_key)
        .await
        .is_err()
    {
        return;
    }

    // auth: first text message within 10 seconds (pings are tolerated)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let first_text = loop {
        let left = deadline - tokio::time::Instant::now();
        match tokio::time::timeout(left, ws::read_message(&mut reader)).await {
            Err(_) => return,
            Ok(Err(_)) => return,
            Ok(Ok(Inbound::Close(_))) => return,
            Ok(Ok(Inbound::Ping(p))) => {
                let _ = writer.write_all(&ws::encode_out(&WsOut::Pong(p))).await;
                continue;
            }
            Ok(Ok(Inbound::Pong(_))) => continue,
            Ok(Ok(Inbound::Binary(_))) => {
                let _ = send_json(
                    &mut writer,
                    &json!({"type": "error", "message": "Invalid pairing token or version"}),
                )
                .await;
                return;
            }
            Ok(Ok(Inbound::Text(t))) => break t,
        }
    };
    let m: Value = serde_json::from_str(&first_text).unwrap_or(Value::Null);
    let token = app.config.resolved_token.clone();
    let supplied = m.get("token").and_then(|t| t.as_str());
    let auth_ok = m.is_object()
        && m.get("type") == Some(&json!("auth"))
        && m.get("version") == Some(&json!(1))
        && supplied
            .map(|t| crate::server::ct_eq(t.as_bytes(), token.as_bytes()))
            .unwrap_or(false);
    if !auth_ok {
        let _ = send_json(
            &mut writer,
            &json!({"type": "error", "message": "Invalid pairing token or version"}),
        )
        .await;
        let _ = writer
            .write_all(&ws::encode_out(&WsOut::Close(1008, String::new())))
            .await;
        return;
    }
    let client_id: Option<String> = m
        .get("client_id")
        .and_then(|c| c.as_str())
        .filter(|c| c.len() == 32 && c.chars().all(|ch| ch.is_ascii_hexdigit()))
        .map(|c| c.to_ascii_lowercase());
    let role = match m.get("role").and_then(|r| r.as_str()).unwrap_or("remote") {
        "remote" => Role::Remote,
        "files" => Role::Files,
        _ => {
            let _ = send_json(
                &mut writer,
                &json!({"type": "error", "message": "Invalid role"}),
            )
            .await;
            let _ = writer
                .write_all(&ws::encode_out(&WsOut::Close(1008, String::new())))
                .await;
            return;
        }
    };

    let done = Arc::new(tokio::sync::Notify::new());
    let (out_tx, out_rx) = tokio::sync::mpsc::channel::<WsOut>(64);

    if role == Role::Remote {
        // single remote controller; the same client_id may reconnect
        let mut check_again = true;
        while check_again {
            check_again = false;
            let kick: Option<(tokio::sync::mpsc::Sender<WsOut>, Arc<tokio::sync::Notify>)> = {
                let guard = app.active.lock().unwrap();
                match guard.as_ref() {
                    Some(active) if client_id.is_some() && active.client_id == client_id => {
                        Some((active.out.clone(), active.done.clone()))
                    }
                    _ => None,
                }
            };
            if let Some((out, prev_done)) = kick {
                let _ = out
                    .send(WsOut::Close(1012, "Controller reconnect".into()))
                    .await;
                let notified = prev_done.notified();
                let _ = tokio::time::timeout(Duration::from_secs(5), notified).await;
                let mut guard = app.active.lock().unwrap();
                if let Some(a) = guard.as_ref() {
                    if Arc::ptr_eq(&a.done, &prev_done) {
                        *guard = None;
                    }
                }
                check_again = true;
                continue;
            }
            let occupied = {
                let mut guard = app.active.lock().unwrap();
                if guard.is_some() {
                    true
                } else {
                    *guard = Some(Active {
                        client_id: client_id.clone(),
                        out: out_tx.clone(),
                        done: done.clone(),
                    });
                    false
                }
            };
            if occupied {
                let _ = send_json(
                    &mut writer,
                    &json!({"type": "error", "message": "Another controller is connected"}),
                )
                .await;
                let _ = writer
                    .write_all(&ws::encode_out(&WsOut::Close(1008, String::new())))
                    .await;
                return;
            }
        }
    }

    let hello = json!({
        "type": "hello", "ok": true,
        "os": crate::server::os_name(),
        "version": 1,
        "backend": app.backend_name.clone(),
        "mic": app.audio.mic_enabled(),
        "speaker": app.audio.speaker_enabled(),
        "role": if role == Role::Files { "files" } else { "remote" },
        "files": app.files_root.is_some(),
    });
    if send_json(&mut writer, &hello).await.is_err() {
        clear_active(&app, &done);
        return;
    }

    if role == Role::Remote {
        app_print(&app, &format!("Paired controller: {peer}"));
    } else {
        app_print(&app, &format!("Paired controller: {peer} (file manager)"));
    }

    let mut session = Session {
        app: app.clone(),
        out: out_tx.clone(),
        role,
        keys: HashMap::new(),
        buttons: HashSet::new(),
        mic: None,
        speaker_task: None,
        uploads: HashMap::new(),
        done: done.clone(),
    };

    let last_seen = Arc::new(AtomicU64::new(now_ms()));
    let writer_task = {
        let mut writer = writer;
        let mut out_rx = out_rx;
        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                let mut buf = ws::encode_out(&msg);
                while let Ok(next) = out_rx.try_recv() {
                    buf.extend(ws::encode_out(&next));
                }
                if writer.write_all(&buf).await.is_err() {
                    break;
                }
                let is_close = matches!(msg, WsOut::Close(_, _));
                let _ = writer.flush().await;
                if is_close {
                    let _ = writer.shutdown().await;
                    break;
                }
            }
        })
    };

    let ping_task = {
        let out = out_tx.clone();
        let last = last_seen.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(ws::PING_INTERVAL).await;
                let idle = now_ms().saturating_sub(last.load(Ordering::Relaxed));
                if idle > ws::PING_TIMEOUT.as_millis() as u64 {
                    let _ = out
                        .send(WsOut::Close(1001, "keep-alive timeout".into()))
                        .await;
                    break;
                }
                if out.send(WsOut::Ping(Vec::new())).await.is_err() {
                    break;
                }
            }
        })
    };

    loop {
        match ws::read_message(&mut reader).await {
            Ok(Inbound::Text(text)) => {
                last_seen.store(now_ms(), Ordering::Relaxed);
                match serde_json::from_str::<Value>(&text) {
                    Ok(v) if v.is_object() => {
                        if let Err(e) = session.event(v).await {
                            let _ = session
                                .send(json!({"type": "error", "message": e.to_string()}))
                                .await;
                        }
                    }
                    Ok(_) => {
                        let _ = session
                            .send(json!({"type": "error", "message": "Expected JSON object"}))
                            .await;
                    }
                    Err(e) => {
                        let _ = session
                            .send(json!({"type": "error", "message": e.to_string()}))
                            .await;
                    }
                }
            }
            Ok(Inbound::Binary(data)) => {
                last_seen.store(now_ms(), Ordering::Relaxed);
                session.binary(&data);
            }
            Ok(Inbound::Ping(p)) => {
                last_seen.store(now_ms(), Ordering::Relaxed);
                let _ = out_tx.send(WsOut::Pong(p)).await;
            }
            Ok(Inbound::Pong(_)) => {
                last_seen.store(now_ms(), Ordering::Relaxed);
            }
            Ok(Inbound::Close(_)) => {
                let _ = out_tx.send(WsOut::Close(1000, String::new())).await;
                break;
            }
            Err(ws::WsError::Closed) => break,
            Err(ws::WsError::Io(_)) => break,
            Err(ws::WsError::Protocol(msg)) => {
                let _ = out_tx.send(WsOut::Close(1002, msg.into())).await;
                break;
            }
        }
    }

    ping_task.abort();
    writer_task.abort();
    session.shutdown().await;
    clear_active(&app, &done);
    done.notify_waiters();
    app_print(&app, "Controller disconnected");
}

impl Session {
    async fn send(&self, v: Value) -> Result<(), String> {
        self.out
            .send(WsOut::Text(v.to_string()))
            .await
            .map_err(|_| "send failed".to_string())
    }

    fn backend(&self) -> Result<Arc<dyn InputBackend>, String> {
        self.app
            .backend
            .clone()
            .ok_or_else(|| "No input backend available".to_string())
    }

    fn release(&mut self) {
        let Some(backend) = self.app.backend.clone() else {
            self.keys.clear();
            self.buttons.clear();
            return;
        };
        let mut tokens: Vec<&KeyToken> = self.keys.values().collect();
        tokens.reverse();
        for token in tokens {
            let _ = backend.release(token);
        }
        for btn in &self.buttons {
            let _ = backend.release_button(*btn);
        }
        self.keys.clear();
        self.buttons.clear();
    }

    async fn stop_mic(&mut self) {
        if let Some(mut mic) = self.mic.take() {
            mic.stop();
        }
    }

    async fn stop_speaker(&mut self) {
        if let Some(task) = self.speaker_task.take() {
            task.abort();
            let _ = task.await;
        }
    }

    async fn shutdown(mut self) {
        self.release();
        self.stop_mic().await;
        self.stop_speaker().await;
        self.cleanup_uploads();
    }

    fn cleanup_uploads(&mut self) {
        for up in self.uploads.values() {
            let _ = std::fs::remove_file(&up.part);
        }
        self.uploads.clear();
    }

    // ---- events ----------------------------------------------------------

    async fn event(&mut self, m: Value) -> Result<(), String> {
        let t = m.get("type").and_then(|t| t.as_str()).unwrap_or("");
        match t {
            "ping" => {
                self.send(json!({"type": "pong", "t": m.get("t").cloned().unwrap_or(Value::Null)}))
                    .await?;
                Ok(())
            }
            "release_all" => {
                self.release();
                Ok(())
            }
            "key" => self.event_key(&m),
            "mouse_button" => self.event_button(&m),
            "mouse_move" => {
                let backend = self.backend()?;
                backend.mouse_move(
                    m.get("dx").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("dy").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                )?;
                Ok(())
            }
            "mouse_scroll" => {
                let backend = self.backend()?;
                backend.scroll(
                    m.get("dx").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                    m.get("dy").and_then(|v| v.as_i64()).unwrap_or(0) as i32,
                )?;
                Ok(())
            }
            "text" => self.event_text(m).await,
            "mic_start" => self.event_mic_start(m).await,
            "mic_stop" => {
                self.stop_mic().await;
                Ok(())
            }
            "speaker_start" => self.event_speaker_start().await,
            "speaker_stop" => {
                self.stop_speaker().await;
                Ok(())
            }
            t if t.starts_with("files.") => self.files_event(m).await,
            other => Err(format!("Unknown event type: {other}")),
        }
    }

    fn event_key(&mut self, m: &Value) -> Result<(), String> {
        if self.role == Role::Files {
            return Err("Input and audio are disabled on file manager connections".into());
        }
        let code = m
            .get("code")
            .and_then(|c| c.as_str())
            .ok_or("missing key code")?
            .to_string();
        let down = m.get("down") == Some(&json!(true));
        if down {
            let backend = self.backend()?;
            if let std::collections::hash_map::Entry::Vacant(entry) = self.keys.entry(code.clone())
            {
                let token = backend.key(&code)?;
                backend.press(&token, false)?;
                entry.insert(token);
            } else if m.get("repeat") == Some(&json!(true)) {
                let token = self.keys[&code].clone();
                backend.press(&token, true)?;
            }
            Ok(())
        } else if let Some(token) = self.keys.remove(&code) {
            self.backend()?.release(&token)?;
            Ok(())
        } else {
            Ok(())
        }
    }

    fn event_button(&mut self, m: &Value) -> Result<(), String> {
        if self.role == Role::Files {
            return Err("Input and audio are disabled on file manager connections".into());
        }
        let name = m.get("button").and_then(|b| b.as_str()).unwrap_or("");
        let btn = match name {
            "left" => 0u8,
            "middle" => 1u8,
            "right" => 2u8,
            _ => return Err("Unsupported mouse button".into()),
        };
        let down = m.get("down") == Some(&json!(true));
        if down {
            let backend = self.backend()?;
            if !self.buttons.contains(&btn) {
                backend.press_button(btn)?;
                self.buttons.insert(btn);
            }
        } else if self.buttons.remove(&btn) {
            self.backend()?.release_button(btn)?;
        }
        Ok(())
    }

    async fn event_text(&mut self, m: Value) -> Result<(), String> {
        if self.role == Role::Files {
            return Err("Input and audio are disabled on file manager connections".into());
        }
        let text = m
            .get("text")
            .and_then(|t| t.as_str())
            .ok_or("Text must be a string")?
            .to_string();
        self.release();
        let mode = m
            .get("mode")
            .and_then(|s| s.as_str())
            .unwrap_or("paste")
            .to_string();
        let backend = self.backend()?;
        if mode == "keys" {
            let b = backend.clone();
            tokio::task::spawn_blocking(move || b.type_text(&text))
                .await
                .map_err(|e| e.to_string())??;
        } else {
            // native unicode typing first (X11/Windows/macOS); fall back to
            // the v1 clipboard route when the backend cannot type unicode.
            let native = {
                let b = backend.clone();
                let text2 = text.clone();
                match tokio::task::spawn_blocking(move || b.type_text(&text2)).await {
                    Ok(Ok(())) => true,
                    Ok(Err(_)) | Err(_) => false,
                }
            };
            if !native {
                // Clipboard paste is explicit; no clipboard reads are performed.
                crate::clipboard::copy_unicode(&text)
                    .await
                    .map_err(|e| e.to_string())?;
                tokio::time::sleep(Duration::from_millis(45)).await;
                let mut combo: Vec<&str> = Vec::new();
                if cfg!(target_os = "macos") {
                    combo.push("MetaLeft");
                } else {
                    combo.push("ControlLeft");
                }
                if mode == "terminal" && !cfg!(target_os = "macos") {
                    combo.push("ShiftLeft");
                }
                combo.push("KeyV");
                let mut held: Vec<KeyToken> = Vec::new();
                let mut result: Result<(), String> = Ok(());
                for code in &combo {
                    match backend.key(code) {
                        Ok(token) => {
                            if let Err(e) = backend.press(&token, false) {
                                result = Err(e);
                                break;
                            }
                            held.push(token);
                        }
                        Err(e) => {
                            result = Err(e);
                            break;
                        }
                    }
                }
                for token in held.iter().rev() {
                    let _ = backend.release(token);
                }
                result?;
            }
        }
        self.send(json!({
            "type": "text_status", "ok": true,
            "message": format!("Text delivered using {mode}"),
        }))
        .await?;
        Ok(())
    }

    async fn event_mic_start(&mut self, m: Value) -> Result<(), String> {
        if self.role == Role::Files {
            return Err("Input and audio are disabled on file manager connections".into());
        }
        let rate = m.get("rate").and_then(|r| r.as_u64()).unwrap_or(0) as u32;
        self.stop_mic().await;
        let out = self.out.clone();
        let on_error: crate::audio::OnError = std::sync::Arc::new(move |msg: String| {
            let _ = out.try_send(WsOut::Text(
                json!({"type": "error", "message": msg, "area": "mic"}).to_string(),
            ));
        });
        match self.app.audio.start_mic(rate, on_error).await {
            Ok(stream) => {
                self.mic = Some(stream);
                let msg = if self.app.config.virtual_mic {
                    "Peripheral Remote Microphone active"
                } else {
                    "Receiver mic output active"
                };
                self.send(json!({"type": "audio_status", "area": "mic", "message": msg}))
                    .await?;
                Ok(())
            }
            Err(e) => {
                self.stop_mic().await;
                Err(e)
            }
        }
    }

    async fn event_speaker_start(&mut self) -> Result<(), String> {
        if self.role == Role::Files {
            return Err("Input and audio are disabled on file manager connections".into());
        }
        self.stop_speaker().await;
        let out = self.out.clone();
        let on_error: crate::audio::OnError = std::sync::Arc::new(move |msg: String| {
            let _ = out.try_send(WsOut::Text(
                json!({"type": "error", "message": msg, "area": "speaker"}).to_string(),
            ));
        });
        match self.app.audio.start_speaker(on_error).await {
            Ok(mut route) => {
                let (rate, channels) = (route.rate, route.channels);
                self.send(json!({"type": "speaker_format", "rate": rate, "channels": channels}))
                    .await?;
                self.send(json!({"type": "audio_status", "area": "speaker", "message": "Receiving audio"}))
                    .await?;
                let out = self.out.clone();
                self.speaker_task = Some(tokio::spawn(async move {
                    while let Some(frame) = route.rx.recv().await {
                        if out.send(WsOut::Binary(frame)).await.is_err() {
                            break;
                        }
                    }
                }));
                Ok(())
            }
            Err(e) => {
                self.stop_speaker().await;
                Err(e)
            }
        }
    }

    // ---- file manager ------------------------------------------------------

    async fn files_event(&mut self, m: Value) -> Result<(), String> {
        let rid = m.get("id").and_then(|i| i.as_u64()).unwrap_or(0) as u32;
        let full_type = m.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let action = full_type
            .strip_prefix("files.")
            .unwrap_or_default()
            .to_string();
        let Some(root) = self.app.files_root.clone() else {
            return self
                .files_reply_err(rid, &action, "File manager is disabled on this receiver")
                .await;
        };
        let str_arg = |key: &str| -> String {
            m.get(key)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let res: Result<Value, String> = match action.as_str() {
            "write" => {
                let content = str_arg("content");
                let path = str_arg("path");
                let encoding = if str_arg("encoding").is_empty() {
                    "utf-8".to_string()
                } else {
                    str_arg("encoding")
                };
                let create_dirs = m.get("create_dirs") == Some(&json!(true));
                crate::files::write_text(&root, &path, &content, &encoding, create_dirs)
                    .await
                    .map(|n| json!({ "size": n }))
                    .map_err(|e| e.0)
            }
            "mkdir" => crate::files::make_dirs(&root, &str_arg("path"))
                .await
                .map(|p| json!({ "path": p }))
                .map_err(|e| e.0),
            "newfile" => {
                let content = str_arg("content");
                let path = str_arg("path");
                let encoding = if str_arg("encoding").is_empty() {
                    "utf-8".to_string()
                } else {
                    str_arg("encoding")
                };
                let overwrite = m.get("overwrite") == Some(&json!(true));
                crate::files::create_file(&root, &path, &content, &encoding, overwrite)
                    .await
                    .map(|p| json!({ "path": p }))
                    .map_err(|e| e.0)
            }
            "rename" => crate::files::rename(&root, &str_arg("path"), &str_arg("to"))
                .await
                .map(|p| json!({ "path": p }))
                .map_err(|e| e.0),
            "move" => {
                let path = str_arg("path");
                let name = path.rsplit('/').next().unwrap_or_default().to_string();
                let dest = str_arg("dest");
                let to = if dest.is_empty() {
                    name
                } else {
                    format!("{dest}/{name}")
                };
                crate::files::rename(&root, &path, &to)
                    .await
                    .map(|p| json!({ "path": p }))
                    .map_err(|e| e.0)
            }
            "copy" => crate::files::copy(&root, &str_arg("path"), &str_arg("dest"))
                .await
                .map(|p| json!({ "path": p }))
                .map_err(|e| e.0),
            "delete" => {
                let paths: Vec<String> = m
                    .get("paths")
                    .and_then(|p| p.as_array())
                    .map(|seq| {
                        seq.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                crate::files::delete(&root, &paths).await.map_err(|e| e.0)
            }
            "upload.begin" => return self.upload_begin(&m, rid, &action, &root).await,
            "upload.end" => return self.upload_end(rid, &action, &root).await,
            "upload.cancel" => {
                if let Some(up) = self.uploads.remove(&rid) {
                    drop(up.file);
                    let _ = std::fs::remove_file(&up.part);
                }
                Ok(json!({"discarded": true}))
            }
            other => Err(format!("Unknown file action: {other}")),
        };
        match res {
            Ok(extra) => {
                self.files_reply_ok(rid, &action, extra).await?;
            }
            Err(e) => {
                self.files_reply_err(rid, &action, &e).await?;
            }
        }
        Ok(())
    }

    async fn upload_begin(
        &mut self,
        m: &Value,
        rid: u32,
        action: &str,
        root: &std::path::Path,
    ) -> Result<(), String> {
        if self.uploads.contains_key(&rid) {
            return Err("Upload id already in use".into());
        }
        let name =
            crate::files::safe_upload_name(m.get("name").and_then(|v| v.as_str()).unwrap_or(""))
                .map_err(|e| e.0)?;
        let dir = crate::files::resolve(
            root,
            Some(m.get("dir").and_then(|v| v.as_str()).unwrap_or("")),
            true,
        )
        .map_err(|e| e.0)?;
        if !dir.is_dir() {
            return Err("Destination is not a directory".into());
        }
        let mut final_path = dir.clone();
        for seg in name.split('/') {
            final_path = final_path.join(seg);
        }
        if final_path.exists() && m.get("overwrite") != Some(&json!(true)) {
            return Err("File already exists".into());
        }
        if let Some(parent) = final_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let part = final_path.with_file_name(format!(
            "{}.moob-part",
            final_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
        ));
        let file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        self.uploads.insert(
            rid,
            UploadState {
                file,
                part,
                final_path,
                received: 0,
                size: m.get("size").and_then(|v| v.as_i64()).unwrap_or(-1),
                last_ack: 0,
                error: None,
            },
        );
        self.files_reply_ok(rid, action, json!({"received": 0}))
            .await
    }

    async fn upload_end(
        &mut self,
        rid: u32,
        action: &str,
        root: &std::path::Path,
    ) -> Result<(), String> {
        let Some(up) = self.uploads.remove(&rid) else {
            return self.files_reply_err(rid, action, "Unknown upload id").await;
        };
        drop(up.file);
        if let Some(err) = up.error {
            let _ = std::fs::remove_file(&up.part);
            return self.files_reply_err(rid, action, &err).await;
        }
        if up.size >= 0 && up.received != up.size as u64 {
            let _ = std::fs::remove_file(&up.part);
            return self
                .files_reply_err(
                    rid,
                    action,
                    &format!("Size mismatch: got {} of {} bytes", up.received, up.size),
                )
                .await;
        }
        if let Err(e) = std::fs::rename(&up.part, &up.final_path) {
            let _ = std::fs::remove_file(&up.part);
            return self.files_reply_err(rid, action, &e.to_string()).await;
        }
        self.files_reply_ok(
            rid,
            action,
            json!({
                "path": crate::files::rel_name(root, &up.final_path),
                "size": up.received,
            }),
        )
        .await
    }

    async fn files_reply_ok(&mut self, rid: u32, action: &str, extra: Value) -> Result<(), String> {
        let mut obj = json!({"type": "files.result", "id": rid, "action": action, "ok": true});
        if let (Value::Object(dst), Value::Object(src)) = (&mut obj, &extra) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        self.send(obj).await
    }

    async fn files_reply_err(&mut self, rid: u32, action: &str, error: &str) -> Result<(), String> {
        self.send(json!({
            "type": "files.result", "id": rid, "action": action, "ok": false, "error": error,
        }))
        .await
    }

    // ---- binary frames ---------------------------------------------------

    fn binary(&mut self, msg: &[u8]) {
        if msg.first() == Some(&0x03) && msg.len() >= 5 {
            let rid = u32::from_be_bytes([msg[1], msg[2], msg[3], msg[4]]);
            self.upload_chunk(rid, &msg[5..]);
            return;
        }
        if self.mic.is_none()
            || msg.first() != Some(&0x01)
            || msg.len() < 3
            || msg.len() % 2 != 1
            || msg.len() > 65537
        {
            return;
        }
        if let Some(mic) = self.mic.as_mut() {
            let _ = mic.feed(&msg[1..]);
        }
    }

    fn upload_chunk(&mut self, rid: u32, data: &[u8]) {
        let Some(up) = self.uploads.get_mut(&rid) else {
            return;
        };
        if up.error.is_some() || data.len() > (1 << 20) {
            return;
        }
        use std::io::Write;
        if let Err(e) = up.file.write_all(data) {
            up.error = Some(e.to_string());
            return;
        }
        up.received += data.len() as u64;
        if up.size >= 0 && up.received > up.size as u64 + 4096 {
            up.error = Some("Uploaded more bytes than announced".into());
        }
        let should_ack = (up.size >= 0 && up.received >= up.size as u64)
            || up.received - up.last_ack >= (2 << 20);
        let ack = if should_ack { Some(up.received) } else { None };
        if let Some(received) = ack {
            up.last_ack = received;
            let msg = json!({"type": "files.upload.ack", "id": rid, "received": received});
            let _ = self.out.try_send(WsOut::Text(msg.to_string()));
        }
    }
}
