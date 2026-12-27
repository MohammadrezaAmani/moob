//! Linux virtual kernel input device (uinput). Works on Wayland and X11.

use super::keymap;
use super::{InputBackend, KeyToken};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;

// uinput ioctl numbers (linux/uinput.h)
const UI_DEV_CREATE: libc::c_ulong = 0x5501;
const UI_SET_EVBIT: libc::c_ulong = 0x40045564; // _IOW('U', 100, int)
const UI_SET_KEYBIT: libc::c_ulong = 0x40045565; // _IOW('U', 101, int)
const UI_SET_RELBIT: libc::c_ulong = 0x40045566; // _IOW('U', 102, int)

// input.h constants
const EV_SYN: libc::c_int = 0x00;
const EV_KEY: libc::c_int = 0x01;
const EV_REL: libc::c_int = 0x02;
const REL_X: libc::c_int = 0;
const REL_Y: libc::c_int = 1;
const REL_HWHEEL: libc::c_int = 6;
const REL_WHEEL: libc::c_int = 8;

// struct uinput_user_dev is 1116 bytes on 64-bit platforms:
// name[80], input_id (4 x u16), ff_effects_max (i32), absmax/min/flat/fuzz[64]
const USER_DEV_SIZE: usize = 80 + 8 + 4 + 4 * 64 * 4;

pub struct UinputBackend {
    fd: File,
}

fn ioctl(fd: std::os::unix::io::RawFd, req: libc::c_ulong, val: libc::c_int) -> Result<(), String> {
    // glibc declares the request as c_ulong; musl as c_int
    #[cfg(target_env = "musl")]
    let req = req as libc::c_int;
    let rc = unsafe { libc::ioctl(fd, req, val) };
    if rc < 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(())
    }
}

impl UinputBackend {
    pub fn new() -> Result<Self, String> {
        let file = OpenOptions::new()
            .write(true)
            .open("/dev/uinput")
            .map_err(|e| e.to_string())?;
        let fd = file.as_raw_fd();
        ioctl(fd, UI_SET_EVBIT, EV_SYN)?;
        ioctl(fd, UI_SET_EVBIT, EV_KEY)?;
        ioctl(fd, UI_SET_EVBIT, EV_REL)?;
        for (_, code) in keymap::EVDEV {
            ioctl(fd, UI_SET_KEYBIT, *code as libc::c_int)?;
        }
        for rel in [REL_X, REL_Y, REL_HWHEEL, REL_WHEEL] {
            ioctl(fd, UI_SET_RELBIT, rel)?;
        }
        let mut dev = [0u8; USER_DEV_SIZE];
        let name = b"Moob Remote";
        dev[..name.len()].copy_from_slice(name);
        // struct input_id { bustype u16, vendor, product, version } at offset 80
        dev[80..82].copy_from_slice(&0x03u16.to_le_bytes()); // BUS_USB
        dev[82..84].copy_from_slice(&0x1234u16.to_le_bytes());
        dev[84..86].copy_from_slice(&0x5678u16.to_le_bytes());
        dev[86..88].copy_from_slice(&1u16.to_le_bytes());
        {
            use std::os::unix::io::FromRawFd;
            let mut raw = unsafe { File::from_raw_fd(fd) };
            let res = raw.write_all(&dev).map_err(|e| e.to_string());
            std::mem::forget(raw); // keep ownership in `file`
            res?;
        }
        ioctl(fd, UI_DEV_CREATE, 0)?;
        Ok(UinputBackend { fd: file })
    }

    fn emit(&self, ev_type: u16, code: u16, value: i32) -> Result<(), String> {
        let mut buf = [0u8; 24]; // struct input_event on 64-bit
        buf[16..18].copy_from_slice(&ev_type.to_le_bytes());
        buf[18..20].copy_from_slice(&code.to_le_bytes());
        buf[20..24].copy_from_slice(&value.to_le_bytes());
        use std::os::unix::io::FromRawFd;
        let mut raw = unsafe { File::from_raw_fd(self.fd.as_raw_fd()) };
        let res = raw.write_all(&buf).map_err(|e| e.to_string());
        std::mem::forget(raw);
        res
    }

    fn syn(&self) -> Result<(), String> {
        self.emit(EV_SYN as u16, 0, 0)
    }
}

impl InputBackend for UinputBackend {
    fn name(&self) -> &'static str {
        "uinput"
    }

    fn key(&self, code: &str) -> Result<KeyToken, String> {
        let suffix = keymap::linux_key_name(code)
            .and_then(|s| keymap::evdev_code(&s))
            .ok_or_else(|| format!("Unsupported uinput key: {code}"))?;
        Ok(KeyToken::LinuxUinput(suffix))
    }

    fn press(&self, token: &KeyToken, repeat: bool) -> Result<(), String> {
        let KeyToken::LinuxUinput(code) = token else {
            return Err("uinput backend received a foreign token".into());
        };
        self.emit(EV_KEY as u16, *code, if repeat { 2 } else { 1 })?;
        self.syn()
    }

    fn release(&self, token: &KeyToken) -> Result<(), String> {
        let KeyToken::LinuxUinput(code) = token else {
            return Err("uinput backend received a foreign token".into());
        };
        self.emit(EV_KEY as u16, *code, 0)?;
        self.syn()
    }

    fn press_button(&self, button: u8) -> Result<(), String> {
        self.emit(EV_KEY as u16, 0x110 + button as u16, 1)?;
        self.syn()
    }

    fn release_button(&self, button: u8) -> Result<(), String> {
        self.emit(EV_KEY as u16, 0x110 + button as u16, 0)?;
        self.syn()
    }

    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.emit(EV_REL as u16, REL_X as u16, dx)?;
        self.emit(EV_REL as u16, REL_Y as u16, dy)?;
        self.syn()
    }

    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.emit(EV_REL as u16, REL_HWHEEL as u16, dx)?;
        self.emit(EV_REL as u16, REL_WHEEL as u16, dy)?;
        self.syn()
    }

    fn type_text(&self, _text: &str) -> Result<(), String> {
        Err("Unicode typing unavailable in uinput; use paste mode".into())
    }
}
