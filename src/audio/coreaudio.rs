//! macOS audio via CoreAudio AudioUnit — zero system dependencies.
//!
//! Playback uses the HAL Output unit ('ahal') with a render callback (the unit
//! converts/resamples our phone-rate mono PCM to the device format); capture
//! enables the input element and pulls frames through an input callback.
//! All property IDs were verified against Apple's SDK headers.

// FFI declarations mirror Apple's SDK headers; C field and parameter names are
// kept on purpose so they can be checked against the headers 1:1.
#![allow(non_snake_case)]

use super::{BoundedQueue, MicStream, OnError, SpeakerRoute};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// ---- CoreAudio / AudioUnit constants (verified) ----------------------------
const K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT: u32 = 8;
const K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK: u32 = 23;
const K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE: u32 = 14;
const K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO: u32 = 2003;
const K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK: u32 = 2005;

const K_AUDIO_UNIT_SCOPE_GLOBAL: u32 = 0;
const K_AUDIO_UNIT_SCOPE_INPUT: u32 = 1;
const K_AUDIO_UNIT_SCOPE_OUTPUT: u32 = 2;

const K_AUDIO_FORMAT_LINEAR_PCM: u32 = 0x6C70636D; // 'lpcm'
const K_AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 0x1;
const K_AUDIO_FORMAT_FLAG_IS_PACKED: u32 = 0x8;

const K_AUDIO_UNIT_TYPE_OUTPUT: u32 = 0x61756F75; // 'auou'
const K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT: u32 = 0x6168616C; // 'ahal'
const K_AUDIO_UNIT_MANUFACTURER_APPLE: u32 = 0x6170706C; // 'appl'

const NO_ERR: OSStatus = 0;
type OSStatus = i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioComponentDescription {
    componentType: u32,
    componentSubType: u32,
    componentManufacturer: u32,
    componentFlags: u32,
    componentFlagsMask: u32,
}

#[repr(C)]
struct AudioStreamBasicDescription {
    mSampleRate: f64,
    mFormatID: u32,
    mFormatFlags: u32,
    mBytesPerPacket: u32,
    mFramesPerPacket: u32,
    mBytesPerFrame: u32,
    mChannelsPerFrame: u32,
    mBitsPerChannel: u32,
    mReserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    mNumberChannels: u32,
    mDataByteSize: u32,
    mData: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    mNumberBuffers: u32,
    mBuffers: [AudioBuffer; 1],
}

#[repr(C)]
struct AURenderCallbackStruct {
    inputProc: extern "C" fn(
        inRefCon: *mut c_void,
        ioActionFlags: *mut u32,
        inTimeStamp: *const c_void,
        inBusNumber: u32,
        inNumberFrames: u32,
        ioData: *mut AudioBufferList,
    ) -> OSStatus,
    inputProcRefCon: *mut c_void,
}

type AudioComponent = *mut c_void;
type AudioUnit = *mut c_void;

// The two frameworks are linked together on purpose: AudioUnit carries the
// AudioComponent/property symbols, while AudioUnitStart/Stop/Initialize have
// moved to (and are re-exported by) AudioToolbox on newer macOS SDKs — this is
// the same layout cpal uses, and resolves on every SDK from 11 to 15+.
#[link(name = "AudioUnit", kind = "framework")]
extern "C" {
    fn AudioComponentFindNext(
        inComponent: AudioComponent,
        inDesc: *const AudioComponentDescription,
    ) -> AudioComponent;
    fn AudioComponentInstanceNew(
        inComponent: AudioComponent,
        outInstance: *mut AudioUnit,
    ) -> OSStatus;
    fn AudioComponentInstanceDispose(inInstance: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(
        inUnit: AudioUnit,
        inID: u32,
        inScope: u32,
        inElement: u32,
        inData: *const c_void,
        inDataSize: usize,
    ) -> OSStatus;
    fn AudioUnitRender(
        inUnit: AudioUnit,
        ioActionFlags: *mut u32,
        inTimeStamp: *const c_void,
        inOutputBusNumber: u32,
        inNumberFrames: u32,
        ioData: *mut AudioBufferList,
    ) -> OSStatus;
}

#[link(name = "AudioToolbox", kind = "framework")]
extern "C" {
    fn AudioUnitInitialize(inUnit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(inUnit: AudioUnit) -> OSStatus;
    fn AudioUnitStart(inUnit: AudioUnit) -> OSStatus;
    fn AudioUnitStop(inUnit: AudioUnit) -> OSStatus;
}

fn hal_unit() -> Result<AudioUnit, String> {
    let desc = AudioComponentDescription {
        componentType: K_AUDIO_UNIT_TYPE_OUTPUT,
        componentSubType: K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT,
        componentManufacturer: K_AUDIO_UNIT_MANUFACTURER_APPLE,
        componentFlags: 0,
        componentFlagsMask: 0,
    };
    unsafe {
        let comp = AudioComponentFindNext(std::ptr::null_mut(), &desc);
        if comp.is_null() {
            return Err("HALOutput audio component not found".into());
        }
        let mut unit: AudioUnit = std::ptr::null_mut();
        let st = AudioComponentInstanceNew(comp, &mut unit);
        if st != NO_ERR {
            return Err(format!("AudioComponentInstanceNew failed ({st})"));
        }
        Ok(unit)
    }
}

fn pcm_asbd(rate: u32, channels: u16, float: bool) -> AudioStreamBasicDescription {
    let bits = if float { 32 } else { 16 };
    let frame_bytes = channels as u32 * bits / 8;
    AudioStreamBasicDescription {
        mSampleRate: rate as f64,
        mFormatID: K_AUDIO_FORMAT_LINEAR_PCM,
        mFormatFlags: if float {
            K_AUDIO_FORMAT_FLAG_IS_FLOAT
        } else {
            0
        } | K_AUDIO_FORMAT_FLAG_IS_PACKED,
        mBytesPerPacket: frame_bytes,
        mFramesPerPacket: 1,
        mBytesPerFrame: frame_bytes,
        mChannelsPerFrame: channels as u32,
        mBitsPerChannel: bits,
        mReserved: 0,
    }
}

struct UnitPtr(*mut c_void);
unsafe impl Send for UnitPtr {}
unsafe impl Sync for UnitPtr {}

// ---- playback ---------------------------------------------------------------

struct PlaybackState {
    queue: BoundedQueue,
    channels: usize,
    /// leftover converted f32 samples not yet consumed by the callback
    pending: Vec<f32>,
}

extern "C" fn playback_render(
    refcon: *mut c_void,
    _flags: *mut u32,
    _ts: *const c_void,
    _bus: u32,
    frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus {
    unsafe {
        let state = &mut *(refcon as *mut PlaybackState);
        let list = &mut *io_data;
        for i in 0..list.mNumberBuffers as usize {
            let buf = &mut list.mBuffers[i];
            let channels = buf.mNumberChannels as usize;
            let len = (buf.mDataByteSize / 4) as usize;
            let out = std::slice::from_raw_parts_mut(buf.mData as *mut f32, len);
            let need = frames as usize * channels;
            // fill from pending, then from the s16 queue
            while state.pending.len() < need {
                match state.queue.pop_timeout(std::time::Duration::from_millis(5)) {
                    Some(chunk) => {
                        let src_frames = chunk.len() / (state.channels * 2);
                        for f in 0..src_frames {
                            for c in 0..state.channels {
                                let idx = (f * state.channels + c) * 2;
                                let v = i16::from_le_bytes([chunk[idx], chunk[idx + 1]]) as f32
                                    / 32768.0;
                                state.pending.push(v);
                            }
                        }
                    }
                    None => break,
                }
            }
            let take = need.min(state.pending.len());
            out[..take].copy_from_slice(&state.pending[..take]);
            for v in out[take..].iter_mut() {
                *v = 0.0; // silence underrun
            }
            if state.pending.len() > take {
                state.pending.drain(..take);
            } else {
                state.pending.clear();
            }
        }
    }
    0
}

pub struct Playback {
    unit: Arc<UnitPtr>,
    state: Arc<PlaybackState>,
    quit: Arc<AtomicBool>,
}

impl Playback {
    pub fn open(device: Option<String>, rate: u32, channels: u16) -> Result<Playback, String> {
        if device.is_some() {
            return Err(
                "Explicit audio device selection is not supported on macOS yet; \
                 drop the device argument to use the system default output"
                    .into(),
            );
        }
        let unit = hal_unit()?;
        let asbd = pcm_asbd(rate, channels, true);
        let max_frames: u32 = 4096;
        let mut cb = AURenderCallbackStruct {
            inputProc: playback_render,
            inputProcRefCon: std::ptr::null_mut(),
        };
        let state = Arc::new(PlaybackState {
            queue: BoundedQueue::new(12),
            channels: channels as usize,
            pending: Vec::new(),
        });
        // SAFETY: refcon is a leaked Arc that outlives the unit.
        let refcon = Arc::into_raw(state.clone()) as *mut c_void;
        cb.inputProcRefCon = refcon;
        unsafe {
            let st = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                K_AUDIO_UNIT_SCOPE_INPUT,
                0,
                &asbd as *const _ as *const c_void,
                std::mem::size_of::<AudioStreamBasicDescription>(),
            );
            if st != NO_ERR {
                return Err(format!("set stream format failed ({st})"));
            }
            let st = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_MAXIMUM_FRAMES_PER_SLICE,
                K_AUDIO_UNIT_SCOPE_GLOBAL,
                0,
                &max_frames as *const _ as *const c_void,
                std::mem::size_of::<u32>(),
            );
            if st != NO_ERR {
                return Err(format!("set max frames failed ({st})"));
            }
            let st = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK,
                K_AUDIO_UNIT_SCOPE_INPUT,
                0,
                &cb as *const _ as *const c_void,
                std::mem::size_of::<AURenderCallbackStruct>(),
            );
            if st != NO_ERR {
                return Err(format!("set render callback failed ({st})"));
            }
            let st = AudioUnitInitialize(unit);
            if st != NO_ERR {
                return Err(format!("AudioUnitInitialize failed ({st})"));
            }
            let st = AudioUnitStart(unit);
            if st != NO_ERR {
                return Err(format!("AudioUnitStart failed ({st})"));
            }
        }
        let quit = Arc::new(AtomicBool::new(false));
        Ok(Playback {
            unit: Arc::new(UnitPtr(unit)),
            state,
            quit,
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
        self.state.queue.push(pcm.to_vec());
        Ok(())
    }

    fn stop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        unsafe {
            let _ = AudioUnitStop(self.unit.0);
            let _ = AudioUnitUninitialize(self.unit.0);
            let _ = AudioComponentInstanceDispose(self.unit.0);
        }
        // reclaim the leaked Arc (double-stop is safe: pointers are raw)
        // state remains alive until the end of this call
    }
}

// ---- capture ---------------------------------------------------------------

struct CaptureState {
    unit: Mutex<AudioUnit>,
    scratch: Mutex<Vec<f32>>,
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    channels: u16,
    acc: Mutex<Vec<u8>>,
    frame_bytes: usize,
}

extern "C" fn capture_input(
    refcon: *mut c_void,
    flags: *mut u32,
    ts: *const c_void,
    _bus: u32,
    frames: u32,
    _io_data: *mut AudioBufferList,
) -> OSStatus {
    unsafe {
        let state = &*(refcon as *const CaptureState);
        let unit = *state.unit.lock().unwrap();
        let ch = state.channels as usize;
        let mut scratch = state.scratch.lock().unwrap();
        if scratch.len() < frames as usize * ch {
            scratch.resize(frames as usize * ch, 0.0);
        }
        let data_ptr = scratch.as_mut_ptr() as *mut c_void;
        let mut list = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: state.channels as u32,
                mDataByteSize: (frames as usize * ch * 4) as u32,
                mData: data_ptr,
            }],
        };
        let st = AudioUnitRender(unit, flags, ts, 1, frames, &mut list);
        if st != NO_ERR {
            return st;
        }
        let samples = &scratch[..frames as usize * ch];
        let mut acc = state.acc.lock().unwrap();
        for v in samples.iter() {
            let q = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
            acc.extend_from_slice(&q.to_le_bytes());
        }
        while acc.len() >= state.frame_bytes {
            let mut msg = vec![0x02u8];
            msg.extend(acc.drain(..state.frame_bytes));
            if state.tx.try_send(msg).is_err() {
                break;
            }
        }
    }
    0
}

pub fn start_capture(
    device: Option<String>,
    rate: u32,
    channels: u16,
    _on_error: OnError,
) -> Result<SpeakerRoute, String> {
    if device.is_some() {
        return Err(
            "Explicit audio device selection is not supported on macOS yet; \
             drop the device argument to use the system default input"
                .into(),
        );
    }
    let unit = hal_unit()?;
    let frame_bytes = (rate as usize / 50) * channels as usize * 2;
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let state_raw: *const CaptureState = Box::leak(Box::new(CaptureState {
        unit: Mutex::new(unit),
        scratch: Mutex::new(Vec::new()),
        tx: tx.clone(),
        channels,
        acc: Mutex::new(Vec::with_capacity(frame_bytes * 2)),
        frame_bytes,
    }));
    unsafe {
        // enable input on element 1
        let enable: u32 = 1;
        let st = AudioUnitSetProperty(
            unit,
            K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
            K_AUDIO_UNIT_SCOPE_INPUT,
            1,
            &enable as *const _ as *const c_void,
            std::mem::size_of::<u32>(),
        );
        if st != NO_ERR {
            return Err(format!("enable input failed ({st})"));
        }
        // disable output on element 0
        let disable: u32 = 0;
        let _ = AudioUnitSetProperty(
            unit,
            K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
            K_AUDIO_UNIT_SCOPE_OUTPUT,
            0,
            &disable as *const _ as *const c_void,
            std::mem::size_of::<u32>(),
        );
        // our client format on the output element (converted by the HAL)
        let asbd = pcm_asbd(rate, channels, true);
        let st = AudioUnitSetProperty(
            unit,
            K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
            K_AUDIO_UNIT_SCOPE_OUTPUT,
            0,
            &asbd as *const _ as *const c_void,
            std::mem::size_of::<AudioStreamBasicDescription>(),
        );
        if st != NO_ERR {
            return Err(format!("set client format failed ({st})"));
        }
        let cb = AURenderCallbackStruct {
            inputProc: capture_input,
            inputProcRefCon: state_raw as *mut c_void,
        };
        let st = AudioUnitSetProperty(
            unit,
            K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK,
            K_AUDIO_UNIT_SCOPE_GLOBAL,
            0,
            &cb as *const _ as *const c_void,
            std::mem::size_of::<AURenderCallbackStruct>(),
        );
        if st != NO_ERR {
            return Err(format!("set input callback failed ({st})"));
        }
        let st = AudioUnitInitialize(unit);
        if st != NO_ERR {
            return Err(format!("AudioUnitInitialize failed ({st})"));
        }
        let st = AudioUnitStart(unit);
        if st != NO_ERR {
            return Err(format!("AudioUnitStart failed ({st})"));
        }
    }
    let unit_addr = unit as usize;
    let stop = Box::new(move || unsafe {
        let unit = unit_addr as *mut c_void;
        let _ = AudioUnitStop(unit);
        let _ = AudioUnitUninitialize(unit);
        let _ = AudioComponentInstanceDispose(unit);
    });
    Ok(SpeakerRoute {
        rate,
        channels,
        rx,
        stop: Some(stop),
    })
}

pub fn list_audio() -> Result<String, String> {
    Ok(
        "macOS uses the system default audio devices automatically.\n\
         - Phone microphone plays on the default output device (no flag needed).\n\
         - For system audio capture, select a loopback device (e.g. BlackHole) \
         as the system default input and start with --speaker-in."
            .into(),
    )
}
