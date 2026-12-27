//! Windows audio via WASAPI — no PortAudio, no system dependencies:
//! microphone playback on the default (or `--mic-out`) render endpoint,
//! zero-dependency system-audio loopback (`--system-audio`), and explicit
//! capture devices (`--speaker-in`).

use super::{BoundedQueue, MicStream, OnError, SpeakerRoute};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, EDataFlow, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
    WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// Streaming linear resampler with interpolation carried across chunks.
struct Resampler {
    ratio: f64, // dst_rate / src_rate
    src_ch: usize,
    dst_ch: usize,
    pos: f64,        // next output position, in source-frame units (may be negative)
    carry: Vec<f32>, // last source frame of the previous chunk
}

impl Resampler {
    fn new(src_rate: u32, src_ch: u16, dst_rate: u32, dst_ch: u16) -> Resampler {
        Resampler {
            ratio: dst_rate as f64 / src_rate as f64,
            src_ch: src_ch as usize,
            dst_ch: dst_ch as usize,
            pos: 0.0,
            carry: vec![0.0; src_ch as usize],
        }
    }

    /// `sample(frame, ch)` must resolve frames in `-1 .. src_frames` where -1
    /// is the previous chunk's last frame (carry).
    fn emit<F: FnMut(i64, usize) -> f32>(
        &mut self,
        src_frames: usize,
        sample: &mut F,
        out: &mut Vec<f32>,
    ) {
        while self.pos.floor() + 1.0 < src_frames as f64 {
            let a = self.pos.floor();
            let t = self.pos - a;
            for ch in 0..self.dst_ch {
                let s0 = sample(a as i64, ch % self.src_ch);
                let s1 = sample(a as i64 + 1, ch % self.src_ch);
                out.push(s0 + (s1 - s0) * t as f32);
            }
            self.pos += 1.0 / self.ratio;
        }
        self.pos -= src_frames as f64;
    }
}

struct ComGuard;
impl ComGuard {
    fn new() -> windows::core::Result<ComGuard> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // S_OK (0) or S_FALSE (1): the thread is initialized either way
        if hr.is_ok() || hr.0 == 1 {
            Ok(ComGuard)
        } else {
            Err(windows::core::Error::from_hresult(hr))
        }
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn find_device(
    enumerator: &IMMDeviceEnumerator,
    flow: EDataFlow,
    name: Option<&str>,
) -> windows::core::Result<IMMDevice> {
    let name = name.filter(|n| !n.is_empty());
    let Some(name) = name else {
        return unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) };
    };
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)? };
    let count = unsafe { collection.GetCount()? };
    for i in 0..count {
        let device = unsafe { collection.Item(i)? };
        if let Ok(id) = unsafe { device.GetId() } {
            if let Ok(id_str) = unsafe { id.to_string() } {
                if id_str.to_lowercase().contains(&name.to_lowercase()) {
                    return Ok(device);
                }
            }
        }
    }
    unsafe { enumerator.GetDefaultAudioEndpoint(flow, eConsole) }
}

// ---- microphone playback ----------------------------------------------------

pub struct Playback {
    queue: Arc<BoundedQueue>,
    quit: Arc<AtomicBool>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Playback {
    pub fn open(device: Option<String>, rate: u32, channels: u16) -> Result<Playback, String> {
        let queue = Arc::new(BoundedQueue::new(12));
        let quit = Arc::new(AtomicBool::new(false));
        let (q2, quit2) = (queue.clone(), quit.clone());
        let thread = std::thread::Builder::new()
            .name("moob-wasapi-out".into())
            .spawn(move || {
                let Ok(_com) = ComGuard::new() else { return };
                let run = (|| -> windows::core::Result<()> {
                    let enumerator: IMMDeviceEnumerator =
                        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
                    let endpoint = find_device(&enumerator, eRender, device.as_deref())?;
                    let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None)? };
                    let mix = unsafe { client.GetMixFormat()? };
                    let fmt = unsafe { *mix };
                    unsafe {
                        client.Initialize(
                            AUDCLNT_SHAREMODE_SHARED,
                            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            200_000, // 20 ms buffer duration (100ns units)
                            0,
                            mix,
                            None,
                        )?;
                    }
                    let render: IAudioRenderClient = unsafe { client.GetService()? };
                    let buffer_frames = unsafe { client.GetBufferSize()? };
                    let event = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }?;
                    unsafe { client.SetEventHandle(event)? };
                    unsafe { client.Start()? };
                    let dst_frame_bytes = fmt.nChannels as usize * 4;
                    let mut resampler =
                        Resampler::new(rate, channels, fmt.nSamplesPerSec, fmt.nChannels);
                    let mut pending: Vec<f32> = Vec::new();
                    loop {
                        if quit2.load(Ordering::Relaxed) {
                            break;
                        }
                        if unsafe { WaitForSingleObject(event, 100) } != WAIT_OBJECT_0 {
                            continue;
                        }
                        let padding = unsafe { client.GetCurrentPadding()? };
                        let avail = buffer_frames - padding;
                        if avail == 0 {
                            continue;
                        }
                        let data: *mut u8 = match unsafe { render.GetBuffer(avail) } {
                            Ok(d) => d,
                            Err(_) => continue,
                        };
                        let need = avail as usize * dst_frame_bytes;
                        // feed the resampler until we have enough destination samples
                        while pending.len() * 4 < need {
                            match q2.pop_timeout(std::time::Duration::from_millis(200)) {
                                Some(chunk) => {
                                    let src_frames = chunk.len() / (channels as usize * 2);
                                    let carry: Vec<f32> = resampler.carry.clone();
                                    let mut get = |frame: i64, ch: usize| -> f32 {
                                        if frame < 0 {
                                            carry.get(ch).copied().unwrap_or(0.0)
                                        } else if (frame as usize) < src_frames {
                                            let idx = (frame as usize * channels as usize + ch) * 2;
                                            i16::from_le_bytes([chunk[idx], chunk[idx + 1]]) as f32
                                                / 32768.0
                                        } else {
                                            0.0
                                        }
                                    };
                                    let mut out = Vec::with_capacity(
                                        (src_frames as f64 * resampler.ratio * channels as f64)
                                            as usize
                                            * 2,
                                    );
                                    resampler.emit(src_frames, &mut get, &mut out);
                                    pending.extend(out);
                                    // refresh carry from this chunk's last frame
                                    if src_frames > 0 {
                                        for ch in 0..channels as usize {
                                            let idx =
                                                ((src_frames - 1) * channels as usize + ch) * 2;
                                            resampler.carry[ch] =
                                                i16::from_le_bytes([chunk[idx], chunk[idx + 1]])
                                                    as f32
                                                    / 32768.0;
                                        }
                                    }
                                }
                                None => break,
                            }
                        }
                        let out =
                            unsafe { std::slice::from_raw_parts_mut(data as *mut f32, need / 4) };
                        for (i, o) in out.iter_mut().enumerate() {
                            *o = pending.get(i).copied().unwrap_or(0.0);
                        }
                        if pending.len() * 4 > need {
                            pending.drain(..need / 4);
                        } else {
                            pending.clear();
                        }
                        unsafe { render.ReleaseBuffer(avail, 0)? };
                    }
                    unsafe { client.Stop()? };
                    unsafe {
                        let _ = CloseHandle(event);
                    }
                    Ok(())
                })();
                if let Err(e) = run {
                    // surfaced by the caller's on_error if a stream exists
                    let _ = e;
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Playback {
            queue,
            quit,
            thread: std::sync::Mutex::new(Some(thread)),
        })
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

impl MicStream for Playback {
    fn feed(&mut self, pcm: &[u8]) -> Result<(), String> {
        self.queue.push(pcm.to_vec());
        Ok(())
    }

    fn stop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

// ---- capture / loopback -------------------------------------------------------

enum CaptureKind {
    Loopback,
    Device,
}

fn start_capture_inner(
    kind: CaptureKind,
    device: Option<String>,
    rate: u32,
    channels: u16,
    on_error: OnError,
) -> Result<SpeakerRoute, String> {
    let quit = Arc::new(AtomicBool::new(false));
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let quit2 = quit.clone();
    let on_error2 = on_error;
    let thread = std::thread::Builder::new()
        .name("moob-wasapi-in".into())
        .spawn(move || {
            let Ok(_com) = ComGuard::new() else { return };
            let run = (|| -> windows::core::Result<()> {
                let enumerator: IMMDeviceEnumerator =
                    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
                let endpoint = match kind {
                    CaptureKind::Loopback => unsafe {
                        enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?
                    },
                    CaptureKind::Device => find_device(&enumerator, eCapture, device.as_deref())?,
                };
                let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None)? };
                let mix = unsafe { client.GetMixFormat()? };
                let fmt = unsafe { *mix };
                let flags = match kind {
                    CaptureKind::Loopback => AUDCLNT_STREAMFLAGS_LOOPBACK,
                    CaptureKind::Device => 0,
                };
                unsafe {
                    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, mix, None)?
                };
                let capture: IAudioCaptureClient = unsafe { client.GetService()? };
                unsafe { client.Start()? };
                let mut resampler =
                    Resampler::new(fmt.nSamplesPerSec, fmt.nChannels, rate, channels);
                let mut acc: Vec<u8> = Vec::new();
                let frame_bytes = (rate as usize / 50) * channels as usize * 2;
                loop {
                    if quit2.load(Ordering::Relaxed) {
                        break;
                    }
                    while unsafe { capture.GetNextPacketSize()? } > 0 {
                        let mut data: *mut u8 = std::ptr::null_mut();
                        let mut frames = 0u32;
                        let mut pflags = 0u32;
                        unsafe {
                            capture.GetBuffer(&mut data, &mut frames, &mut pflags, None, None)?
                        };
                        if frames > 0 && !data.is_null() && pflags & 0x2 == 0 {
                            let samples = unsafe {
                                std::slice::from_raw_parts(
                                    data as *const f32,
                                    frames as usize * fmt.nChannels as usize,
                                )
                            };
                            let src_frames = frames as usize;
                            let src_ch = resampler.src_ch;
                            let carry: Vec<f32> = resampler.carry.clone();
                            let mut get = |frame: i64, ch: usize| -> f32 {
                                if frame < 0 {
                                    carry.get(ch).copied().unwrap_or(0.0)
                                } else if (frame as usize) < src_frames {
                                    samples[frame as usize * src_ch + ch]
                                } else {
                                    0.0
                                }
                            };
                            let mut out: Vec<f32> = Vec::with_capacity(
                                (src_frames as f64 * resampler.ratio) as usize * channels as usize,
                            );
                            resampler.emit(src_frames, &mut get, &mut out);
                            for ch in 0..resampler.src_ch {
                                let idx = (src_frames - 1) * resampler.src_ch + ch;
                                resampler.carry[ch] = samples.get(idx).copied().unwrap_or(0.0);
                            }
                            for v in out {
                                let q = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                                acc.extend_from_slice(&q.to_le_bytes());
                            }
                        }
                        unsafe { capture.ReleaseBuffer(frames)? };
                        while acc.len() >= frame_bytes {
                            let mut msg = vec![0x02u8];
                            msg.extend(acc.drain(..frame_bytes));
                            if tx.blocking_send(msg).is_err() {
                                unsafe { client.Stop()? };
                                return Ok(());
                            }
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                unsafe { client.Stop()? };
                Ok(())
            })();
            if let Err(e) = run {
                on_error2(format!("System audio capture stopped: {e}"));
            }
        })
        .map_err(|e| e.to_string())?;
    let stop = Box::new(move || {
        quit.store(true, Ordering::Relaxed);
        let _ = thread.join();
    });
    Ok(SpeakerRoute {
        rate,
        channels,
        rx,
        stop: Some(stop),
    })
}

pub fn start_loopback(rate: u32, channels: u16, on_error: OnError) -> Result<SpeakerRoute, String> {
    start_capture_inner(CaptureKind::Loopback, None, rate, channels, on_error)
}

pub fn start_capture(
    device: Option<String>,
    rate: u32,
    channels: u16,
    on_error: OnError,
) -> Result<SpeakerRoute, String> {
    start_capture_inner(CaptureKind::Device, device, rate, channels, on_error)
}

pub fn list_audio() -> Result<String, String> {
    std::thread::Builder::new()
        .name("moob-wasapi-list".into())
        .spawn(move || -> Result<String, String> {
            let _com = ComGuard::new().map_err(|e| e.to_string())?;
            let enumerator: IMMDeviceEnumerator = unsafe {
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| e.to_string())?
            };
            let mut out = String::new();
            for flow in [eRender, eCapture] {
                out.push_str(if flow == eRender {
                    "== Output devices (pass one as --mic-out) =="
                } else {
                    "\n== Input devices (pass one as --speaker-in) =="
                });
                out.push('\n');
                let Ok(collection) =
                    (unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) })
                else {
                    continue;
                };
                let count = unsafe { collection.GetCount().unwrap_or(0) };
                for i in 0..count {
                    let Ok(device) = (unsafe { collection.Item(i) }) else {
                        continue;
                    };
                    let id = unsafe { device.GetId() }.ok();
                    if let Some(s) = id.and_then(|i| unsafe { i.to_string().ok() }) {
                        out.push_str(&format!("  {s}\n"));
                    }
                }
            }
            Ok(out + "\nTip: match devices by an ID substring.")
        })
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "audio listing thread panicked".to_string())?
}
