//! Audio routing.
//!
//! Linux keeps the two v1 PipeWire/PulseAudio routes (virtual microphone via a
//! null-sink + remap source, system audio via the default sink monitor) using
//! pactl/paplay/parec — no extra dependencies. New in v2: native playback and
//! capture backends (ALSA via dlopen on Linux, WASAPI on Windows, CoreAudio on
//! macOS) so the microphone works out of the box everywhere, and Windows gets
//! zero-dependency system-audio loopback.

#[cfg(target_os = "linux")]
pub mod pulse;

#[cfg(target_os = "linux")]
pub mod alsa;
#[cfg(target_os = "macos")]
pub mod coreaudio;
#[cfg(windows)]
pub mod wasapi;

use crate::config::Config;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::Mutex;

pub type OnError = Arc<dyn Fn(String) + Send + Sync>;

pub trait MicStream: Send + Sync {
    fn feed(&mut self, pcm: &[u8]) -> Result<(), String>;
    fn stop(&mut self);
}

/// Speaker route: frames arrive prefixed with `0x02` (v1 protocol).
/// Dropping the route stops the producer (used by the session pump task).
pub struct SpeakerRoute {
    pub rate: u32,
    pub channels: u16,
    pub rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
    pub stop: Option<Box<dyn FnOnce() + Send>>,
}

impl Drop for SpeakerRoute {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

/// Loaded pulse modules owned by this process, unloaded on exit (Linux).
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct PulseState {
    modules: Mutex<Vec<String>>,
    sink: Mutex<Option<String>>,
}

#[cfg(target_os = "linux")]
impl PulseState {
    pub fn cleanup(&self) {
        for module in self.modules.lock().unwrap().iter().rev() {
            let _ = pulse::pactl(&["unload-module", module]);
        }
        self.modules.lock().unwrap().clear();
    }
}

pub struct Router {
    pub config: Config,
    #[cfg(target_os = "linux")]
    pub state: Arc<PulseState>,
}

impl Router {
    pub fn new(config: Config) -> Self {
        Router {
            config,
            #[cfg(target_os = "linux")]
            state: Arc::new(PulseState::default()),
        }
    }

    /// v2: the phone microphone always has a route (native playback), unless
    /// audio is provably unavailable — errors surface at mic_start instead.
    pub fn mic_enabled(&self) -> bool {
        true
    }

    pub fn speaker_enabled(&self) -> bool {
        self.config.speaker_ready()
    }

    // `on_error` is consumed by the PulseAudio route on Linux; the native
    // backends surface errors synchronously at start time instead.
    #[allow(unused_variables)]
    pub async fn start_mic(
        &self,
        rate: u32,
        on_error: OnError,
    ) -> Result<Box<dyn MicStream>, String> {
        if !(8000..=192_000).contains(&rate) {
            return Err("Unsupported microphone sample rate".into());
        }
        #[cfg(target_os = "linux")]
        if self.config.virtual_mic {
            let sink = self.ensure_virtual_mic()?;
            return pulse::start_mic_stream(&sink, rate, on_error).await;
        }
        let device = self.config.mic_out.clone();
        native_mic(device, rate, 1)
    }

    pub async fn start_speaker(&self, on_error: OnError) -> Result<SpeakerRoute, String> {
        let rate = self.config.speaker_rate;
        let channels = self.config.speaker_channels;
        #[cfg(target_os = "linux")]
        if self.config.system_audio {
            let sink = pulse::default_sink()?;
            let source = format!("{sink}.monitor");
            return pulse::start_speaker_stream(&source, rate, channels, on_error).await;
        }
        if let Some(device) = self.config.speaker_in.clone() {
            return native_speaker(Some(device), rate, channels, on_error);
        }
        #[cfg(windows)]
        if self.config.system_audio {
            return wasapi::start_loopback(rate, channels, on_error);
        }
        #[cfg(target_os = "macos")]
        if self.config.system_audio {
            return Err(
                "System audio capture is not supported on macOS; pass --speaker-in with a \
                 loopback input device (e.g. BlackHole)"
                    .into(),
            );
        }
        Err(
            "Start receiver with --system-audio on Linux, or pass --speaker-in with an \
             explicit monitor/loopback device"
                .into(),
        )
    }

    #[cfg(target_os = "linux")]
    fn ensure_virtual_mic(&self) -> Result<String, String> {
        let mut sink = self.state.sink.lock().unwrap();
        if let Some(s) = sink.clone() {
            return Ok(s);
        }
        pulse::check_tools()?;
        let name = format!("peripheral_mic_{}", std::process::id());
        pulse::create_virtual_mic(&name, &self.state)?;
        *sink = Some(name.clone());
        Ok(name)
    }

    pub fn cleanup(&self) {
        #[cfg(target_os = "linux")]
        self.state.cleanup();
    }
}

/// Native microphone playback (phone audio -> local output device).
#[allow(unused_variables)]
fn native_mic(
    device: Option<String>,
    rate: u32,
    channels: u16,
) -> Result<Box<dyn MicStream>, String> {
    #[cfg(target_os = "linux")]
    {
        let dev = device.unwrap_or_else(|| "default".into());
        Ok(Box::new(alsa::Playback::open(&dev, rate, channels)?))
    }
    #[cfg(windows)]
    {
        Ok(Box::new(wasapi::Playback::open(device, rate, channels)?))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Box::new(coreaudio::Playback::open(device, rate, channels)?))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Err("No native audio backend on this platform".into())
}

/// Native speaker capture (local input/monitor device -> phone).
#[allow(unused_variables)]
fn native_speaker(
    device: Option<String>,
    rate: u32,
    channels: u16,
    on_error: OnError,
) -> Result<SpeakerRoute, String> {
    #[cfg(target_os = "linux")]
    {
        let dev = device.unwrap_or_else(|| "default".into());
        alsa::start_capture(&dev, rate, channels, on_error)
    }
    #[cfg(windows)]
    {
        wasapi::start_capture(device, rate, channels, on_error)
    }
    #[cfg(target_os = "macos")]
    {
        coreaudio::start_capture(device, rate, channels, on_error)
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    Err("No native audio backend on this platform".into())
}

/// Human-readable audio device listing (the `moob list-audio` command).
pub async fn list_audio(_config: &Config) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        if crate::clipboard::which_bin("pactl").is_ok() {
            return pulse::list_audio().await;
        }
        Err(
            "No audio listing tool available. sudo dnf install pulseaudio-utils   \
             # Debian/Ubuntu: sudo apt install pulseaudio-utils"
                .into(),
        )
    }
    #[cfg(windows)]
    {
        return wasapi::list_audio();
    }
    #[cfg(target_os = "macos")]
    {
        return coreaudio::list_audio();
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = config;
        Err("No audio listing tool available on this platform".into())
    }
}

/// Simple bounded byte queue shared between feed/capture and playback threads.
pub struct BoundedQueue {
    inner: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
    cv: std::sync::Condvar,
    max_chunks: usize,
}

impl BoundedQueue {
    pub fn new(max_chunks: usize) -> Self {
        BoundedQueue {
            inner: std::sync::Mutex::new(std::collections::VecDeque::new()),
            cv: std::sync::Condvar::new(),
            max_chunks,
        }
    }

    /// Push, dropping the oldest chunk when the queue is full.
    pub fn push(&self, data: Vec<u8>) {
        let mut q = self.inner.lock().unwrap();
        if q.len() >= self.max_chunks {
            q.pop_front();
        }
        q.push_back(data);
        self.cv.notify_one();
    }

    /// Blocking pop with timeout; None on timeout.
    pub fn pop_timeout(&self, dur: std::time::Duration) -> Option<Vec<u8>> {
        let deadline = std::time::Instant::now() + dur;
        let mut q = self.inner.lock().unwrap();
        loop {
            if let Some(data) = q.pop_front() {
                return Some(data);
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, _) = self.cv.wait_timeout(q, deadline - now).unwrap();
            q = guard;
        }
    }
}
