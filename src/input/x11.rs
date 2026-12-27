//! X11 XTEST backend (X11 and XWayland), via x11rb with runtime-dlopened libxcb.
//!
//! Also implements Unicode text typing by temporarily binding keysyms to an
//! unused keycode (the classic xdotool technique), which v1 delegated to pynput.

use super::keymap;
use super::{InputBackend, KeyToken};
use std::sync::Mutex;
use x11rb::connection::Connection as _;
use x11rb::connection::RequestConnection as _;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const X_KEYPRESS: u8 = 2;
const X_KEYRELEASE: u8 = 3;
const X_BUTTONPRESS: u8 = 4;
const X_BUTTONRELEASE: u8 = 5;
const X_MOTIONNOTIFY: u8 = 6;

pub struct XTestBackend {
    conn: Mutex<RustConnection>,
    /// keycode (>=8) whose keysyms are all zero — used for temporary binding.
    free_keycode: std::sync::atomic::AtomicU8,
    /// keycodes 8..=255 -> keysyms, fetched once for fast keysym lookup.
    mapping: Mutex<std::collections::HashMap<u32, u8>>,
}

impl XTestBackend {
    pub fn new() -> Result<Self, String> {
        if std::env::var_os("DISPLAY").is_none() {
            return Err("DISPLAY is not set".into());
        }
        let (conn, _) = x11rb::connect(None).map_err(|e| e.to_string())?;
        if conn
            .extension_information(x11rb::protocol::xtest::X11_EXTENSION_NAME)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err("XTEST extension is missing".into());
        }
        let backend = XTestBackend {
            conn: Mutex::new(conn),
            free_keycode: std::sync::atomic::AtomicU8::new(0),
            mapping: Mutex::new(std::collections::HashMap::new()),
        };
        backend.load_mapping()?;
        Ok(backend)
    }

    fn load_mapping(&self) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        let reply = conn
            .get_keyboard_mapping(8, 248)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        let per = reply.keysyms_per_keycode.max(1) as usize;
        let mut map = std::collections::HashMap::new();
        let mut free = 0u8;
        for (idx, keycode) in (8u16..=255).enumerate() {
            let start = idx * per;
            if start + per > reply.keysyms.len() {
                break;
            }
            let syms = &reply.keysyms[start..start + per];
            let mut all_zero = true;
            for sym in syms {
                if *sym != 0 {
                    if *sym <= 0x20_ffff {
                        map.insert(*sym, keycode as u8);
                    }
                    all_zero = false;
                }
            }
            if all_zero && free == 0 {
                free = keycode as u8;
            }
        }
        drop(conn);
        *self.mapping.lock().unwrap() = map;
        self.free_keycode
            .store(free, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// keycode that already produces `keysym`, or bind it to the free keycode
    /// for the duration of the press (restores the original mapping afterwards).
    fn keysym_keycode(&self, keysym: u32) -> Result<u8, String> {
        if let Some(kc) = self.mapping.lock().unwrap().get(&keysym) {
            return Ok(*kc);
        }
        let free = self.free_keycode.load(std::sync::atomic::Ordering::SeqCst);
        if free == 0 {
            return Err("no free X keycode to bind the keysym".into());
        }
        let conn = self.conn.lock().unwrap();
        conn.change_keyboard_mapping(1, free, 1, &[keysym])
            .map_err(|e| e.to_string())?
            .check()
            .map_err(|e| e.to_string())?;
        conn.sync().ok();
        Ok(free)
    }

    fn unbind_keycode(&self, keycode: u8) {
        if keycode != self.free_keycode.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.change_keyboard_mapping(1, keycode, 1, &[0]);
            let _ = conn.sync();
        }
    }

    fn fake(&self, type_: u8, detail: u8, x: i16, y: i16, sync: bool) -> Result<(), String> {
        let conn = self.conn.lock().unwrap();
        conn.xtest_fake_input(type_, detail, 0, 0, x, y, 0)
            .map_err(|e| e.to_string())?;
        if sync {
            conn.sync().map_err(|e| e.to_string())
        } else {
            conn.flush().map_err(|e| e.to_string())
        }
    }

    fn tap_keysym(&self, keysym: u32) -> Result<(), String> {
        let kc = self.keysym_keycode(keysym)?;
        let res = (|| {
            self.fake(X_KEYPRESS, kc, 0, 0, true)?;
            self.fake(X_KEYRELEASE, kc, 0, 0, true)
        })();
        self.unbind_keycode(kc);
        res
    }

    fn click_button(&self, button: u8) -> Result<(), String> {
        self.fake(X_BUTTONPRESS, button, 0, 0, false)?;
        self.fake(X_BUTTONRELEASE, button, 0, 0, true)
    }
}

fn unicode_keysym(c: char) -> u32 {
    let cp = c as u32;
    if cp < 0x100 {
        cp
    } else {
        0x0100_0000 | cp
    }
}

impl InputBackend for XTestBackend {
    fn name(&self) -> &'static str {
        "XTest"
    }

    fn key(&self, code: &str) -> Result<KeyToken, String> {
        if let Some(suffix) = keymap::linux_key_name(code) {
            if let Some(evdev) = keymap::evdev_code(&suffix) {
                let kc = evdev as u32 + 8;
                if (8..=255).contains(&kc) {
                    return Ok(KeyToken::X11Keycode(kc as u8));
                }
            }
        }
        if let Some((_, sym)) = keymap::XKEYSYMS.iter().find(|(c, _)| *c == code) {
            if let Some(value) = keymap::keysym_value(sym) {
                return Ok(KeyToken::X11Keysym(value));
            }
        }
        Err(format!("Unsupported key on Linux: {code}"))
    }

    fn press(&self, token: &KeyToken, repeat: bool) -> Result<(), String> {
        match token {
            KeyToken::X11Keycode(kc) => {
                if repeat {
                    self.fake(X_KEYRELEASE, *kc, 0, 0, true)?;
                }
                self.fake(X_KEYPRESS, *kc, 0, 0, true)
            }
            KeyToken::X11Keysym(sym) => self.tap_keysym(*sym),
            _ => Err("XTest backend received a foreign token".into()),
        }
    }

    fn release(&self, token: &KeyToken) -> Result<(), String> {
        match token {
            KeyToken::X11Keycode(kc) => self.fake(X_KEYRELEASE, *kc, 0, 0, true),
            KeyToken::X11Keysym(_) => Ok(()), // tapped at press time
            _ => Err("XTest backend received a foreign token".into()),
        }
    }

    fn press_button(&self, button: u8) -> Result<(), String> {
        self.fake(X_BUTTONPRESS, button + 1, 0, 0, false)
    }

    fn release_button(&self, button: u8) -> Result<(), String> {
        self.fake(X_BUTTONRELEASE, button + 1, 0, 0, true)
    }

    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.fake(
            X_MOTIONNOTIFY,
            1,
            dx.clamp(-32768, 32767) as i16,
            dy.clamp(-32768, 32767) as i16,
            false,
        )
    }

    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String> {
        if dy != 0 {
            let btn = if dy > 0 { 4 } else { 5 };
            for _ in 0..dy.unsigned_abs().min(100) {
                self.click_button(btn)?;
            }
        }
        if dx != 0 {
            let btn = if dx > 0 { 6 } else { 7 };
            for _ in 0..dx.unsigned_abs().min(100) {
                self.click_button(btn)?;
            }
        }
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        for c in text.chars() {
            self.tap_keysym(unicode_keysym(c))?;
        }
        Ok(())
    }
}
