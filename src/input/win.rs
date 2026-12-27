//! Windows input backend via SendInput (replaces v1's pynput on Windows).
//! Unicode text is injected natively with KEYEVENTF_UNICODE — no clipboard tool
//! and no layout dependency.

use super::keymap;
use super::{InputBackend, KeyToken};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};

/// The v1 token carried only a VK; we borrow bit 11 to mark "extended key".
const EXTEND_FLAG: u16 = 0x0800;

/// Keys that must be sent with KEYEVENTF_EXTENDEDKEY (by client code name).
const EXTENDED_CODES: &[&str] = &[
    "Insert",
    "Delete",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "NumpadEnter",
    "NumpadDivide",
];

pub struct WinBackend;

impl WinBackend {
    pub fn new() -> Self {
        WinBackend
    }

    fn send(&self, inputs: &[INPUT]) -> Result<(), String> {
        if inputs.is_empty() {
            return Ok(());
        }
        let ok = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if ok != inputs.len() as u32 {
            return Err(format!("SendInput failed: {}", unsafe { GetLastError().0 }));
        }
        Ok(())
    }

    fn key_input(&self, token: &KeyToken, down: bool) -> Result<(), String> {
        let KeyToken::WinVk(mut vk) = token else {
            return Err("SendInput backend received a foreign token".into());
        };
        let extended = vk & EXTEND_FLAG != 0;
        vk &= !EXTEND_FLAG;
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if extended {
            flags.0 |= KEYEVENTF_EXTENDEDKEY.0;
        }
        if !down {
            flags.0 |= KEYEVENTF_KEYUP.0;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        self.send(&[input])
    }

    fn mouse_input(
        &self,
        dx: i32,
        dy: i32,
        data: u32,
        flags: MOUSE_EVENT_FLAGS,
    ) -> Result<(), String> {
        let input = INPUT {
            r#type: windows::Win32::UI::Input::KeyboardAndMouse::INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        self.send(&[input])
    }
}

impl InputBackend for WinBackend {
    fn name(&self) -> &'static str {
        "SendInput"
    }

    fn key(&self, code: &str) -> Result<KeyToken, String> {
        let mut vk: Option<u16> = None;
        let mut extended = false;
        if EXTENDED_CODES.contains(&code) {
            extended = true;
        }
        if let Some((_, name)) = keymap::NAMES.iter().find(|(c, _)| *c == code) {
            vk = keymap::NAMES_WIN_VK
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| *v);
        }
        if vk.is_none()
            && code.len() >= 2
            && code.starts_with('F')
            && code[1..].parse::<u8>().is_ok()
        {
            let n: u16 = code[1..].parse().unwrap();
            if (1..=24).contains(&n) {
                vk = Some(0x70 + n - 1);
            }
        }
        if vk.is_none() {
            vk = keymap::WIN_VK_EXTRA
                .iter()
                .find(|(c, _)| *c == code)
                .map(|(_, v)| *v);
        }
        if vk.is_none() && code.len() == 4 && code.starts_with("Key") {
            if let Some(c) = code[3..].chars().next() {
                let c = c.to_ascii_uppercase();
                if c.is_ascii_uppercase() {
                    vk = Some(0x41 + (c as u16 - b'A' as u16));
                }
            }
        }
        if vk.is_none() && code.len() == 6 && code.starts_with("Digit") {
            if let Some(d) = code[5..].parse::<u16>().ok() {
                if d <= 9 {
                    vk = Some(0x30 + d);
                }
            }
        }
        if vk.is_none() && code.len() == 7 && code.starts_with("Numpad") {
            if let Some(d) = code[6..].parse::<u16>().ok() {
                if d <= 9 {
                    vk = Some(0x60 + d);
                }
            }
        }
        match vk {
            Some(v) => Ok(KeyToken::WinVk(v | if extended { EXTEND_FLAG } else { 0 })),
            None => Err(format!("Unsupported key on Windows: {code}")),
        }
    }

    fn press(&self, token: &KeyToken, _repeat: bool) -> Result<(), String> {
        self.key_input(token, true)
    }

    fn release(&self, token: &KeyToken) -> Result<(), String> {
        self.key_input(token, false)
    }

    fn press_button(&self, button: u8) -> Result<(), String> {
        let flags = match button {
            0 => MOUSEEVENTF_LEFTDOWN,
            2 => MOUSEEVENTF_RIGHTDOWN,
            1 => MOUSEEVENTF_MIDDLEDOWN,
            _ => return Err("Unsupported mouse button".into()),
        };
        self.mouse_input(0, 0, 0, flags)
    }

    fn release_button(&self, button: u8) -> Result<(), String> {
        let flags = match button {
            0 => MOUSEEVENTF_LEFTUP,
            2 => MOUSEEVENTF_RIGHTUP,
            1 => MOUSEEVENTF_MIDDLEUP,
            _ => return Err("Unsupported mouse button".into()),
        };
        self.mouse_input(0, 0, 0, flags)
    }

    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String> {
        self.mouse_input(dx, dy, 0, MOUSEEVENTF_MOVE)
    }

    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String> {
        const WHEEL_DELTA: i32 = 120;
        if dy != 0 {
            let d = dy.clamp(-100, 100).saturating_mul(WHEEL_DELTA);
            self.mouse_input(0, 0, d as u32, MOUSEEVENTF_WHEEL)?;
        }
        if dx != 0 {
            let d = dx.clamp(-100, 100).saturating_mul(WHEEL_DELTA);
            self.mouse_input(0, 0, d as u32, MOUSEEVENTF_HWHEEL)?;
        }
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut inputs = Vec::with_capacity(units.len() * 2);
        for unit in units {
            for down in [true, false] {
                let mut flags = KEYBD_EVENT_FLAGS(KEYEVENTF_UNICODE.0);
                if !down {
                    flags.0 |= KEYEVENTF_KEYUP.0;
                }
                inputs.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: flags,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
        }
        for chunk in inputs.chunks(64) {
            self.send(chunk)?;
        }
        Ok(())
    }
}

/// Make the Windows console UTF-8 capable so URLs and QR blocks render.
pub unsafe fn console_utf8() {
    use windows::Win32::System::Console::SetConsoleOutputCP;
    let _ = SetConsoleOutputCP(65001);
}
