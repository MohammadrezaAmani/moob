//! PipeWire/PulseAudio routes via the command-line tools, exactly like v1:
//! `pactl` for module management, `paplay` for the virtual-mic sink,
//! `parec` for the default-output monitor. No native library needed.

use super::{MicStream, OnError, PulseState, SpeakerRoute};
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

pub const PULSE_FIX: &str =
    "sudo dnf install pulseaudio-utils   # Debian/Ubuntu: sudo apt install pulseaudio-utils";

fn have(tool: &str) -> bool {
    crate::clipboard::which_bin(tool).is_ok()
}

pub fn check_tools() -> Result<(), String> {
    for tool in ["pactl", "paplay", "parec"] {
        if !have(tool) {
            return Err(format!("pulseaudio-utils is missing. {PULSE_FIX}"));
        }
    }
    // quick liveness probe
    let out = std::process::Command::new("pactl")
        .arg("info")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(_) => Err("PipeWire/PulseAudio server not reachable".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Run pactl synchronously and return its stdout.
pub fn pactl(args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("pactl")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!(
            "pactl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

pub fn create_virtual_mic(name: &str, state: &PulseState) -> Result<(), String> {
    let sink = pactl(&[
        "load-module",
        "module-null-sink",
        &format!("sink_name={name}"),
        "sink_properties=device.description=Peripheral_Remote_Mic_Sink",
        "rate=48000",
        "channels=1",
    ])?;
    state.modules.lock().unwrap().push(sink);
    // remap optional: the sink monitor alone is enough
    if let Ok(module) = pactl(&[
        "load-module",
        "module-remap-source",
        &format!("master={name}.monitor"),
        &format!("source_name=peripheral_microphone_{}", std::process::id()),
        "source_properties=device.description=Peripheral_Remote_Microphone",
        "channels=1",
    ]) {
        state.modules.lock().unwrap().push(module);
    }
    Ok(())
}

pub fn default_sink() -> Result<String, String> {
    pactl(&["get-default-sink"])
}

pub struct PulseMic {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    stop_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl MicStream for PulseMic {
    fn feed(&mut self, pcm: &[u8]) -> Result<(), String> {
        // drop when the writer is behind, like v1's buffer check
        let _ = self.tx.try_send(pcm.to_vec());
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(stop_tx) = self.stop_tx.take() {
            let _ = stop_tx.send(());
        }
    }
}

pub async fn start_mic_stream(
    sink: &str,
    rate: u32,
    on_error: OnError,
) -> Result<Box<dyn MicStream>, String> {
    check_tools()?;
    let mut child = Command::new("paplay")
        .args([
            "--raw",
            "--format=s16le",
            &format!("--rate={rate}"),
            "--channels=1",
            &format!("--device={sink}"),
            "--latency-msec=40",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    if child.try_wait().map_err(|e| e.to_string())?.is_some() {
        return Err("Could not open virtual mic audio sink".into());
    }
    let mut stdin = child
        .stdin
        .take()
        .ok_or("Could not open virtual mic audio sink")?;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut child: Child = child;
    let on_error2 = on_error.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = async {
                while let Some(chunk) = rx.recv().await {
                    if stdin.write_all(&chunk).await.is_err() {
                        break;
                    }
                }
            } => {},
            _ = stop_rx => {},
            _ = child.wait() => {
                on_error2("Virtual mic audio sink stopped".into());
                return;
            }
        }
        let _ = child.start_kill();
        let _ = child.wait().await;
    });
    Ok(Box::new(PulseMic {
        tx,
        stop_tx: Some(stop_tx),
    }))
}

pub async fn start_speaker_stream(
    source: &str,
    rate: u32,
    channels: u16,
    on_error: OnError,
) -> Result<SpeakerRoute, String> {
    check_tools()?;
    let mut child = Command::new("parec")
        .args([
            "--raw",
            "--format=s16le",
            &format!("--rate={rate}"),
            &format!("--channels={channels}"),
            &format!("--device={source}"),
            "--latency-msec=40",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    if child.try_wait().map_err(|e| e.to_string())?.is_some() {
        return Err(format!("Could not open default output monitor: {source}"));
    }
    let mut stdout = child.stdout.take().ok_or("parec stdout missing")?;
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let on_error2 = on_error.clone();
    let frame_bytes = (rate as usize / 50) * channels as usize * 2;
    let handle = tokio::spawn(async move {
        let mut buf: Vec<u8> = Vec::with_capacity(frame_bytes * 4);
        let mut scratch = [0u8; 4096];
        loop {
            while buf.len() < frame_bytes {
                match stdout.read(&mut scratch).await {
                    Ok(0) => {
                        on_error2("System audio stream stopped".into());
                        return;
                    }
                    Ok(n) => buf.extend_from_slice(&scratch[..n]),
                    Err(_) => {
                        on_error2("System audio stream stopped".into());
                        return;
                    }
                }
            }
            let data: Vec<u8> = buf.drain(..frame_bytes).collect();
            let mut frame = vec![0x02u8];
            frame.extend(data);
            if tx.send(frame).await.is_err() {
                return;
            }
        }
    });
    let child_id = child.id();
    let stop = Box::new(move || {
        handle.abort();
        if let Some(id) = child_id {
            #[cfg(unix)]
            unsafe {
                libc::kill(id as libc::pid_t, libc::SIGTERM);
            }
            #[cfg(not(unix))]
            {
                let _ = id;
            }
        }
    });
    Ok(SpeakerRoute {
        rate,
        channels,
        rx,
        stop: Some(stop),
    })
}

pub async fn list_audio() -> Result<String, String> {
    let sinks = std::process::Command::new("pactl")
        .args(["list", "short", "sinks"])
        .output()
        .map_err(|e| e.to_string())?;
    let sources = std::process::Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
        .map_err(|e| e.to_string())?;
    let sinks = String::from_utf8_lossy(&sinks.stdout).trim().to_string();
    let sources = String::from_utf8_lossy(&sources.stdout).trim().to_string();
    let default = default_sink().unwrap_or_else(|_| "unknown".into());
    let sinks_out = if sinks.is_empty() {
        "(none)".to_string()
    } else {
        sinks
    };
    let sources_out = if sources.is_empty() {
        "(none)".to_string()
    } else {
        sources
    };
    Ok(format!(
        "Default sink: {default}\n\n== Sinks (outputs) ==\n{sinks_out}\n\n\
         == Sources (inputs) ==\n{sources_out}\n\n\
         Tip: start with --virtual-mic and select \"Peripheral_Remote_Microphone\"\n\
         as your microphone in the app; --system-audio streams \"{default}.monitor\" back."
    ))
}
