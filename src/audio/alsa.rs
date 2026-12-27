//! ALSA via `dlopen("libasound.so.2")` — zero build-time and hard runtime
//! dependencies: when the library is absent (rare on desktop Linux), audio
//! degrades gracefully with an exact install hint instead of failing to load.
#![allow(dead_code)]

use super::{BoundedQueue, MicStream, OnError, SpeakerRoute};
use std::ffi::{c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

const STREAM_PLAYBACK: libc::c_int = 0;
const STREAM_CAPTURE: libc::c_int = 1;
const ACCESS_RW_INTERLEAVED: libc::c_int = 3;
const FORMAT_S16_LE: libc::c_int = 2;

type Pcm = *mut c_void;

#[allow(non_snake_case)]
#[derive(Clone, Copy)]
struct Alsa {
    dlopen_handle: *mut c_void,
    snd_pcm_open: unsafe extern "C" fn(
        *mut Pcm,
        *const libc::c_char,
        libc::c_int,
        libc::c_int,
    ) -> libc::c_int,
    snd_pcm_set_params: unsafe extern "C" fn(
        Pcm,
        libc::c_int,  // format
        libc::c_int,  // access
        libc::c_uint, // channels
        libc::c_uint, // rate
        libc::c_int,  // soft resample
        libc::c_uint, // latency us
    ) -> libc::c_int,
    snd_pcm_writei: unsafe extern "C" fn(Pcm, *const c_void, libc::c_ulong) -> libc::c_long,
    snd_pcm_readi: unsafe extern "C" fn(Pcm, *mut c_void, libc::c_ulong) -> libc::c_long,
    snd_pcm_recover: unsafe extern "C" fn(Pcm, libc::c_int, libc::c_int) -> libc::c_int,
    snd_pcm_drain: unsafe extern "C" fn(Pcm) -> libc::c_int,
    snd_pcm_close: unsafe extern "C" fn(Pcm) -> libc::c_int,
    snd_strerror: unsafe extern "C" fn(libc::c_int) -> *const libc::c_char,
}

unsafe impl Send for Alsa {}
unsafe impl Sync for Alsa {}

static ALSA: OnceLock<Option<Alsa>> = OnceLock::new();

#[allow(clippy::missing_transmute_annotations)]
fn alsa() -> Option<&'static Alsa> {
    ALSA.get_or_init(|| unsafe {
        let h = libc::dlopen(
            c"libasound.so.2".as_ptr().cast(),
            libc::RTLD_NOW | libc::RTLD_LOCAL,
        );
        if h.is_null() {
            return None;
        }
        let sym = |name: &[u8]| -> *mut c_void {
            let mut c = name.to_vec();
            c.push(0);
            libc::dlsym(h, c.as_ptr().cast())
        };
        macro_rules! need {
            ($name:expr) => {{
                let p = sym($name);
                if p.is_null() {
                    libc::dlclose(h);
                    return None;
                }
                std::mem::transmute(p)
            }};
        }
        Some(Alsa {
            dlopen_handle: h,
            snd_pcm_open: need!(b"snd_pcm_open"),
            snd_pcm_set_params: need!(b"snd_pcm_set_params"),
            snd_pcm_writei: need!(b"snd_pcm_writei"),
            snd_pcm_readi: need!(b"snd_pcm_readi"),
            snd_pcm_recover: need!(b"snd_pcm_recover"),
            snd_pcm_drain: need!(b"snd_pcm_drain"),
            snd_pcm_close: need!(b"snd_pcm_close"),
            snd_strerror: need!(b"snd_strerror"),
        })
    })
    .as_ref()
}

fn strerror(lib: &Alsa, rc: libc::c_int) -> String {
    unsafe {
        let msg = (lib.snd_strerror)(rc);
        if msg.is_null() {
            format!("ALSA error {rc}")
        } else {
            format!("ALSA: {}", CStr::from_ptr(msg).to_string_lossy())
        }
    }
}

fn open_pcm(
    lib: &Alsa,
    device: &str,
    stream: libc::c_int,
    rate: u32,
    channels: u16,
) -> Result<Pcm, String> {
    let dev = CString::new(device).map_err(|_| "Invalid ALSA device name")?;
    let mut pcm: Pcm = std::ptr::null_mut();
    let rc = unsafe { (lib.snd_pcm_open)(&mut pcm, dev.as_ptr(), stream, 0) };
    if rc < 0 {
        return Err(strerror(lib, rc));
    }
    let rc = unsafe {
        (lib.snd_pcm_set_params)(
            pcm,
            FORMAT_S16_LE,
            ACCESS_RW_INTERLEAVED,
            channels as _,
            rate,
            1,
            80_000,
        )
    };
    if rc < 0 {
        unsafe { (lib.snd_pcm_close)(pcm) };
        return Err(strerror(lib, rc));
    }
    Ok(pcm)
}

pub struct Playback {
    pcm: Arc<PcmPtr>,
    queue: Arc<BoundedQueue>,
    quit: Arc<AtomicBool>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

struct PcmPtr(Pcm);
unsafe impl Send for PcmPtr {}
unsafe impl Sync for PcmPtr {}

impl Playback {
    pub fn open(device: &str, rate: u32, channels: u16) -> Result<Playback, String> {
        let Some(lib) = alsa() else {
            return Err("ALSA library not available. sudo dnf install alsa-lib".into());
        };
        let pcm = open_pcm(lib, device, STREAM_PLAYBACK, rate, channels)?;
        let pcm = Arc::new(PcmPtr(pcm));
        let queue = Arc::new(BoundedQueue::new(12));
        let quit = Arc::new(AtomicBool::new(false));
        let (q2, quit2, pcm2) = (queue.clone(), quit.clone(), pcm.clone());
        let thread = std::thread::Builder::new()
            .name("moob-alsa-out".into())
            .spawn(move || {
                loop {
                    if quit2.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(chunk) = q2.pop_timeout(std::time::Duration::from_millis(100)) else {
                        continue;
                    };
                    let mut off = 0usize;
                    while off < chunk.len() {
                        let frames =
                            ((chunk.len() - off) / (channels as usize * 2)) as libc::c_ulong;
                        if frames == 0 {
                            break;
                        }
                        let rc = unsafe {
                            (lib.snd_pcm_writei)(pcm2.0, chunk[off..].as_ptr().cast(), frames)
                        };
                        if rc < 0 {
                            unsafe { (lib.snd_pcm_recover)(pcm2.0, rc as libc::c_int, 1) };
                            continue;
                        }
                        off += rc as usize * channels as usize * 2;
                    }
                }
                unsafe { (lib.snd_pcm_drain)(pcm2.0) };
            })
            .map_err(|e| e.to_string())?;
        Ok(Playback {
            pcm,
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
        if let Some(lib) = alsa() {
            unsafe { (lib.snd_pcm_close)(self.pcm.0) };
        }
    }
}

pub fn start_capture(
    device: &str,
    rate: u32,
    channels: u16,
    on_error: OnError,
) -> Result<SpeakerRoute, String> {
    let Some(lib) = alsa() else {
        return Err("ALSA library not available. sudo dnf install alsa-lib".into());
    };
    let pcm = Arc::new(PcmPtr(open_pcm(
        lib,
        device,
        STREAM_CAPTURE,
        rate,
        channels,
    )?));
    let quit = Arc::new(AtomicBool::new(false));
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let (q2, quit2) = (pcm.clone(), quit.clone());
    let frame_bytes = (rate as usize / 50) * channels as usize * 2;
    let frames_per_read = 1024usize;
    let thread = std::thread::Builder::new()
        .name("moob-alsa-in".into())
        .spawn(move || {
            let mut buf = vec![0u8; frames_per_read * channels as usize * 2];
            let mut acc: Vec<u8> = Vec::with_capacity(frame_bytes * 2);
            loop {
                if quit2.load(Ordering::Relaxed) {
                    return;
                }
                let rc = unsafe {
                    (lib.snd_pcm_readi)(
                        q2.0,
                        buf.as_mut_ptr().cast(),
                        frames_per_read as libc::c_ulong,
                    )
                };
                if rc < 0 {
                    let rec = unsafe { (lib.snd_pcm_recover)(q2.0, rc as libc::c_int, 1) };
                    if rec < 0 {
                        on_error(format!("ALSA capture stopped: {}", strerror(lib, rec)));
                        return;
                    }
                    continue;
                }
                acc.extend_from_slice(&buf[..rc as usize * channels as usize * 2]);
                while acc.len() >= frame_bytes {
                    let mut frame = vec![0x02u8];
                    frame.extend(acc.drain(..frame_bytes));
                    if tx.blocking_send(frame).is_err() {
                        return;
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let pcm_close = pcm.clone();
    let stop = Box::new(move || {
        quit.store(true, Ordering::Relaxed);
        let _ = thread.join();
        if let Some(lib) = alsa() {
            unsafe { (lib.snd_pcm_close)(pcm_close.0) };
        }
    });
    Ok(SpeakerRoute {
        rate,
        channels,
        rx,
        stop: Some(stop),
    })
}
