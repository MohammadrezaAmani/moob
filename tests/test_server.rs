//! WebSocket protocol tests against a real receiver (v1 semantics).

mod common;

use common::{start_server, FakeBackend, Record, WsClient};
use serde_json::json;

#[tokio::test]
async fn auth_and_hello() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("hello");
    let (addr, _app) = start_server(backend, Some(root)).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", Some(&"a".repeat(32))).await;
    let hello = WsClient::recv_json(&mut c.stream).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["ok"], true);
    assert_eq!(hello["version"], 1);
    assert_eq!(hello["role"], "remote");
    assert_eq!(hello["backend"], "fake");
    assert_eq!(hello["files"], true);
    assert_eq!(hello["mic"], true);
}

#[tokio::test]
async fn bad_token_is_rejected() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, Some(common::tmp_root("badtok"))).await;
    let mut c = WsClient::connect(addr, "WRONG", "remote", None).await;
    let msg = WsClient::recv_json(&mut c.stream).await;
    assert_eq!(msg["type"], "error");
    assert!(msg["message"]
        .as_str()
        .unwrap()
        .contains("Invalid pairing token"));
}

#[tokio::test]
async fn ping_pong_echoes_timestamp() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, Some(common::tmp_root("ping"))).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
    let _ = WsClient::recv_json(&mut c.stream).await;
    WsClient::send_json(&mut c.stream, &json!({"type": "ping", "t": 42})).await;
    let pong = WsClient::recv_json(&mut c.stream).await;
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["t"], 42);
}

#[tokio::test]
async fn key_press_release_and_repeat() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend.clone(), Some(common::tmp_root("keys"))).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
    let _ = WsClient::recv_json(&mut c.stream).await;

    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "key", "code": "KeyA", "down": true}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "key", "code": "KeyA", "down": true, "repeat": true}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "key", "code": "KeyA", "down": false}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "mouse_move", "dx": 10, "dy": -5}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "mouse_scroll", "dx": 1, "dy": 3}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "mouse_button", "button": "right", "down": true}),
    )
    .await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "mouse_button", "button": "right", "down": false}),
    )
    .await;
    WsClient::send_json(&mut c.stream, &json!({"type": "release_all"})).await;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let log = backend.log.lock().unwrap().clone();
    assert_eq!(
        log,
        vec![
            Record::Press("KeyA".into(), false),
            Record::Press("KeyA".into(), true),
            Record::Release("KeyA".into()),
            Record::Move(10, -5),
            Record::Scroll(1, 3),
            Record::ButtonPress(2),
            Record::ButtonRelease(2),
        ]
    );
}

#[tokio::test]
async fn unknown_key_returns_error_not_disconnect() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, Some(common::tmp_root("badkey"))).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
    let _ = WsClient::recv_json(&mut c.stream).await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "key", "code": "NoSuchKey", "down": true}),
    )
    .await;
    let err = WsClient::recv_json(&mut c.stream).await;
    assert_eq!(err["type"], "error");
    assert!(err["message"].as_str().unwrap().contains("Unsupported key"));
    // connection stays alive: ping still works
    WsClient::send_json(&mut c.stream, &json!({"type": "ping"})).await;
    let pong = WsClient::recv_json_wait(&mut c.stream, "pong", 10).await;
    assert_eq!(pong["type"], "pong");
}

#[tokio::test]
async fn text_mode_keys_uses_native_typing() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend.clone(), Some(common::tmp_root("text"))).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
    let _ = WsClient::recv_json(&mut c.stream).await;
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "text", "text": "سلام", "mode": "keys"}),
    )
    .await;
    let status = WsClient::recv_json_wait(&mut c.stream, "text_status", 10).await;
    assert_eq!(status["ok"], true);
    assert_eq!(status["message"], "Text delivered using keys");
    let log = backend.log.lock().unwrap().clone();
    assert_eq!(log, vec![Record::Text("سلام".into())]);
}

#[tokio::test]
async fn single_remote_controller_with_reconnect() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend, Some(common::tmp_root("kick"))).await;
    let id = "f".repeat(32);

    let mut c1 = WsClient::connect(addr, "testtoken123", "remote", Some(&id)).await;
    let hello1 = WsClient::recv_json(&mut c1.stream).await;
    assert_eq!(hello1["ok"], true);

    // different client id -> rejected
    let mut c2 = WsClient::connect(addr, "testtoken123", "remote", Some(&"b".repeat(32))).await;
    let err = WsClient::recv_json(&mut c2.stream).await;
    assert_eq!(err["message"], "Another controller is connected");

    // same client id -> kicks c1 and takes over
    let mut c3 = WsClient::connect(addr, "testtoken123", "remote", Some(&id)).await;
    let hello3 = WsClient::recv_json(&mut c3.stream).await;
    assert_eq!(hello3["ok"], true);
    // c1 gets close 1012
    let (op, payload) = WsClient::recv_raw(&mut c1.stream).await;
    assert_eq!(op, 0x8);
    let code = u16::from_be_bytes([payload[0], payload[1]]);
    assert_eq!(code, 1012);
}

#[tokio::test]
async fn files_role_rejects_input_but_allows_files() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("filesrole");
    let (addr, _) = start_server(backend, Some(root.clone())).await;
    let mut c = WsClient::connect(addr, "testtoken123", "files", None).await;
    let hello = WsClient::recv_json(&mut c.stream).await;
    assert_eq!(hello["role"], "files");

    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "key", "code": "KeyA", "down": true}),
    )
    .await;
    let err = WsClient::recv_json(&mut c.stream).await;
    assert!(err["message"]
        .as_str()
        .unwrap()
        .contains("file manager connections"));

    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.mkdir", "id": 1, "path": "d1"}),
    )
    .await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["ok"], true);
    assert!(root.join("d1").is_dir());
}

#[tokio::test]
async fn file_manager_mutations_over_ws() {
    let backend = FakeBackend::new();
    let root = common::tmp_root("wsfiles");
    let (addr, _) = start_server(backend, Some(root.clone())).await;
    let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
    let _ = WsClient::recv_json(&mut c.stream).await;

    // mkdir
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.mkdir", "id": 1, "path": "x"}),
    )
    .await;
    assert_eq!(
        WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await["ok"],
        true
    );
    // newfile
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.newfile", "id": 2, "path": "x/f.txt", "content": "hi"}),
    )
    .await;
    assert_eq!(
        WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await["path"],
        "x/f.txt"
    );
    // write (utf-8 Persian)
    WsClient::send_json(&mut c.stream, &json!({"type": "files.write", "id": 3, "path": "x/f.txt", "content": "دنیا", "encoding": "utf-8"})).await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["ok"], true);
    // rename
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.rename", "id": 4, "path": "x/f.txt", "to": "x/g.txt"}),
    )
    .await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["path"], "x/g.txt");
    // copy
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.copy", "id": 5, "path": "x/g.txt", "dest": ""}),
    )
    .await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["path"], "g.txt");
    // upload via chunked binary frames
    let rid: u32 = 77;
    let data: Vec<u8> = (0..1500u32).map(|i| i as u8).collect();
    WsClient::send_json(&mut c.stream, &json!({"type": "files.upload.begin", "id": rid, "name": "up.bin", "dir": "x", "size": data.len()})).await;
    let _ = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    let mut frame = vec![0x03u8];
    frame.extend(rid.to_be_bytes());
    frame.extend(&data);
    WsClient::send_binary(&mut c.stream, &frame).await;
    let ack = WsClient::recv_json_wait(&mut c.stream, "files.upload.ack", 10).await;
    assert_eq!(ack["received"], data.len());
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.upload.end", "id": rid}),
    )
    .await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["ok"], true);
    assert_eq!(std::fs::read(root.join("x/up.bin")).unwrap(), data);
    // delete
    WsClient::send_json(
        &mut c.stream,
        &json!({"type": "files.delete", "id": 9, "paths": ["x/up.bin", "g.txt"]}),
    )
    .await;
    let res = WsClient::recv_json_wait(&mut c.stream, "files.result", 10).await;
    assert_eq!(res["ok"], true);
    assert_eq!(res["deleted"].as_array().unwrap().len(), 2);
    assert!(!root.join("x/up.bin").exists());
}

#[tokio::test]
async fn disconnect_releases_held_keys() {
    let backend = FakeBackend::new();
    let (addr, _) = start_server(backend.clone(), Some(common::tmp_root("release"))).await;
    {
        let mut c = WsClient::connect(addr, "testtoken123", "remote", None).await;
        let _ = WsClient::recv_json(&mut c.stream).await;
        WsClient::send_json(
            &mut c.stream,
            &json!({"type": "key", "code": "ControlLeft", "down": true}),
        )
        .await;
        WsClient::send_json(
            &mut c.stream,
            &json!({"type": "mouse_button", "button": "left", "down": true}),
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        drop(c);
    }
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let log = backend.log.lock().unwrap().clone();
    assert!(log.contains(&Record::Release("ControlLeft".into())));
    assert!(log.contains(&Record::ButtonRelease(0)));
}
