//! WebSocket protocol implementation (RFC 6455) — server side, hand-rolled on
//! tokio. Handles the handshake, frame codec, fragmentation, control frames and
//! the v1 keep-alive policy (ping every 20s, drop after 60s of silence).

use base64::Engine;
use sha1::{Digest, Sha1};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};

pub const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

#[derive(Debug)]
pub enum WsError {
    Closed,
    Io(std::io::Error),
    Protocol(&'static str),
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::Closed => f.write_str("connection closed"),
            WsError::Io(e) => write!(f, "{e}"),
            WsError::Protocol(m) => f.write_str(m),
        }
    }
}

pub fn accept_key(client_key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(client_key.as_bytes());
    hasher.update(GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

pub const OP_CONT: u8 = 0x0;
pub const OP_TEXT: u8 = 0x1;
pub const OP_BINARY: u8 = 0x2;
pub const OP_CLOSE: u8 = 0x8;
pub const OP_PING: u8 = 0x9;
pub const OP_PONG: u8 = 0xA;

pub const MAX_MESSAGE: u64 = 32 * 1024 * 1024;
const MAX_CONTROL: usize = 125;

/// Outbound message envelope for a session's writer task.
#[derive(Debug)]
pub enum WsOut {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16, String),
}

pub fn encode_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode); // FIN + opcode
    let len = payload.len();
    if len < 126 {
        out.push(len as u8);
    } else if len <= 0xFFFF {
        out.push(126);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(len as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

pub enum Inbound {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(#[allow(dead_code)] Vec<u8>),
    Close(#[allow(dead_code)] u16),
}

struct Frame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

async fn read_exact_or_eof<R: AsyncRead + Unpin>(
    r: &mut R,
    buf: &mut [u8],
) -> Result<usize, WsError> {
    let mut total = 0;
    while total < buf.len() {
        match r.read(&mut buf[total..]).await {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(WsError::Io(e)),
        }
    }
    Ok(total)
}

async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> Result<Frame, WsError> {
    let mut head = [0u8; 2];
    let n = read_exact_or_eof(r, &mut head).await?;
    if n == 0 {
        return Err(WsError::Closed);
    }
    if n < 2 {
        return Err(WsError::Protocol("truncated frame header"));
    }
    let fin = head[0] & 0x80 != 0;
    let rsv = head[0] & 0x70;
    if rsv != 0 {
        return Err(WsError::Protocol("unexpected RSV bits"));
    }
    let opcode = head[0] & 0x0F;
    let masked = head[1] & 0x80 != 0;
    if !masked {
        return Err(WsError::Protocol("client frames must be masked"));
    }
    // RFC 6455: extended length comes before the masking key
    let len = match head[1] & 0x7F {
        126 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).await.map_err(WsError::Io)?;
            u16::from_be_bytes(b) as u64
        }
        127 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b).await.map_err(WsError::Io)?;
            u64::from_be_bytes(b)
        }
        small => small as u64,
    };
    let mut mask = [0u8; 4];
    r.read_exact(&mut mask).await.map_err(WsError::Io)?;
    if opcode >= 0x8 {
        if len > MAX_CONTROL as u64 {
            return Err(WsError::Protocol("control frame too large"));
        }
    } else if len > MAX_MESSAGE {
        return Err(WsError::Protocol("frame too large"));
    }
    let mut payload = vec![0u8; len as usize];
    r.read_exact(&mut payload).await.map_err(WsError::Io)?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
    Ok(Frame {
        fin,
        opcode,
        payload,
    })
}

/// Read one complete (defragmented) message or control event.
pub async fn read_message<R: AsyncRead + Unpin>(r: &mut R) -> Result<Inbound, WsError> {
    let mut first_op: Option<u8> = None;
    let mut acc: Vec<u8> = Vec::new();
    loop {
        let frame = read_frame(r).await?;
        match frame.opcode {
            OP_PING => return Ok(Inbound::Ping(frame.payload)),
            OP_PONG => return Ok(Inbound::Pong(frame.payload)),
            OP_CLOSE => {
                let code = if frame.payload.len() >= 2 {
                    u16::from_be_bytes([frame.payload[0], frame.payload[1]])
                } else {
                    1005
                };
                return Ok(Inbound::Close(code));
            }
            OP_TEXT | OP_BINARY => {
                if first_op.is_some() {
                    return Err(WsError::Protocol(
                        "new data frame during fragmented message",
                    ));
                }
                first_op = Some(frame.opcode);
                acc = frame.payload;
                if frame.fin {
                    break;
                }
            }
            OP_CONT => {
                if first_op.is_none() {
                    return Err(WsError::Protocol("continuation without a start frame"));
                }
                if acc.len() as u64 + frame.payload.len() as u64 > MAX_MESSAGE {
                    return Err(WsError::Protocol("reassembled message too large"));
                }
                acc.extend_from_slice(&frame.payload);
                if frame.fin {
                    break;
                }
            }
            _ => return Err(WsError::Protocol("unknown opcode")),
        }
    }
    match first_op {
        Some(OP_TEXT) => Ok(Inbound::Text(String::from_utf8_lossy(&acc).into_owned())),
        Some(_) => Ok(Inbound::Binary(acc)),
        None => Err(WsError::Protocol("no message")),
    }
}

/// Write the 101 Switching Protocols response with the computed accept key.
pub async fn write_handshake_response<W: AsyncWrite + Unpin>(
    w: &mut W,
    client_key: &str,
) -> Result<(), WsError> {
    use tokio::io::AsyncWriteExt;
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\
         Server: moob/{}\r\n\
         \r\n",
        accept_key(client_key),
        env!("CARGO_PKG_VERSION")
    );
    w.write_all(resp.as_bytes()).await.map_err(WsError::Io)
}

/// Encoded bytes for one outbound message.
pub fn encode_out(m: &WsOut) -> Vec<u8> {
    match m {
        WsOut::Text(t) => encode_frame(OP_TEXT, t.as_bytes()),
        WsOut::Binary(b) => encode_frame(OP_BINARY, b),
        WsOut::Ping(p) => encode_frame(OP_PING, p),
        WsOut::Pong(p) => encode_frame(OP_PONG, p),
        WsOut::Close(code, reason) => {
            let mut payload = code.to_be_bytes().to_vec();
            let reason = reason.as_bytes();
            payload.extend_from_slice(&reason[..reason.len().min(120)]);
            encode_frame(OP_CLOSE, &payload)
        }
    }
}

pub const PING_INTERVAL: Duration = Duration::from_secs(20);
pub const PING_TIMEOUT: Duration = Duration::from_secs(60);
