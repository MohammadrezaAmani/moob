//! macOS input backend via CGEvent + NSEvent (replaces v1's pynput on macOS).
//! Unicode text is injected natively with CGEventKeyboardSetUnicodeString, and
//! media keys are posted as NX system-defined events.

use super::keymap;
use super::{InputBackend, KeyToken};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{
    CGDirectDisplayID, CGEvent, CGEventSource, CGEventTapLocation, CGMouseButton, CGScrollEventUnit,
};

/// CGKeyCode is a plain u16 alias (CoreGraphics/CGRemoteOperation.h).
type CGKeyCode = u16;

use std::sync::Mutex;

// NX event constants (IOKit/hidsystem/ev_keymap.h)
const NX_SUBTYPE_AUX_CONTROL_BUTTONS: i16 = 8;
const NX_PRESSED: isize = 0x0A;
const NX_RELEASED: isize = 0x0B;
const NX_UNSUPPORTED: i64 = 0x100;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

pub fn ax_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

pub struct MacBackend {
    /// bitmask of currently held mouse buttons (to choose Dragged events)
    held: Mutex<u8>,
}

impl MacBackend {
    pub fn new() -> Self {
        MacBackend {
            held: Mutex::new(0),
        }
    }

    fn post(&self, ev: &CGEvent) -> Result<(), String> {
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(ev));
        Ok(())
    }

    /// Current cursor position in CG global (top-left) coordinates.
    fn cursor(&self) -> CGPoint {
        let loc = NSEvent::mouseLocation(); // bottom-left origin
        unsafe {
            let main: CGDirectDisplayID = objc2_core_graphics::CGMainDisplayID();
            let bounds = objc2_core_graphics::CGDisplayBounds(main);
            CGPoint {
                x: loc.x,
                y: bounds.size.height - loc.y,
            }
        }
    }

    fn mouse_event(
        &self,
        ev_type: objc2_core_graphics::CGEventType,
        pos: CGPoint,
        button: CGMouseButton,
    ) -> Result<(), String> {
        let ev = CGEvent::new_mouse_event(None, ev_type, pos, button);
        match ev {
            Some(ev) => self.post(&ev),
            None => Err("CGEventCreateMouseEvent failed".into()),
        }
    }
}

impl InputBackend for MacBackend {
    fn name(&self) -> &'static str {
        "CGEvent"
    }

    fn key(&self, code: &str) -> Result<KeyToken, String> {
        // media & system keys first: NX system-defined events
        let name = keymap::NAMES
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, n)| *n);
        if let Some(name) = name {
            if let Some((_, nx)) = keymap::MAC_NX_KEYTYPE.iter().find(|(n, _)| *n == name) {
                if *nx == NX_UNSUPPORTED {
                    return Err(format!("Unsupported key on Darwin: {code}"));
                }
                return Ok(KeyToken::MacNx(*nx));
            }
            if let Some((_, vk)) = keymap::NAMES_MAC_VK.iter().find(|(n, _)| *n == name) {
                return Ok(KeyToken::MacVk(*vk as u8));
            }
        }
        if let Some((_, vk)) = keymap::MAC_VK_KEYS.iter().find(|(c, _)| *c == code) {
            return Ok(KeyToken::MacVk(*vk as u8));
        }
        if let Some((_, vk)) = keymap::MAC_VK_F.iter().find(|(c, _)| *c == code) {
            return Ok(KeyToken::MacVk(*vk as u8));
        }
        if let Some((_, vk)) = keymap::MAC_VK_EXTRA.iter().find(|(c, _)| *c == code) {
            return Ok(KeyToken::MacVk(*vk as u8));
        }
        Err(format!("Unsupported key on Darwin: {code}"))
    }

    fn press(&self, token: &KeyToken, _repeat: bool) -> Result<(), String> {
        match token {
            KeyToken::MacVk(vk) => {
                let ev = CGEvent::new_keyboard_event(None, *vk as CGKeyCode, true);
                match ev {
                    Some(ev) => self.post(&ev),
                    None => Err("CGEventCreateKeyboardEvent failed".into()),
                }
            }
            KeyToken::MacNx(nx) => {
                let key = *nx as isize;
                let ev = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                    NSEventType::SystemDefined,
                    CGPoint { x: 0.0, y: 0.0 },
                    NSEventModifierFlags(0),
                    0.0,
                    0,
                    None,
                    NX_SUBTYPE_AUX_CONTROL_BUTTONS,
                    (key << 16) | (NX_PRESSED << 8),
                    -1,
                );
                let ev = ev.ok_or("NSEvent system key failed")?;
                if let Some(cg) = ev.CGEvent() {
                    self.post(&cg)?;
                }
                Ok(())
            }
            _ => Err("CGEvent backend received a foreign token".into()),
        }
    }

    fn release(&self, token: &KeyToken) -> Result<(), String> {
        match token {
            KeyToken::MacVk(vk) => {
                let ev = CGEvent::new_keyboard_event(None, *vk as CGKeyCode, false);
                match ev {
                    Some(ev) => self.post(&ev),
                    None => Err("CGEventCreateKeyboardEvent failed".into()),
                }
            }
            KeyToken::MacNx(nx) => {
                let key = *nx as isize;
                let ev = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
                    NSEventType::SystemDefined,
                    CGPoint { x: 0.0, y: 0.0 },
                    NSEventModifierFlags(0),
                    0.0,
                    0,
                    None,
                    NX_SUBTYPE_AUX_CONTROL_BUTTONS,
                    (key << 16) | (NX_RELEASED << 8),
                    -1,
                );
                let ev = ev.ok_or("NSEvent system key failed")?;
                if let Some(cg) = ev.CGEvent() {
                    self.post(&cg)?;
                }
                Ok(())
            }
            _ => Err("CGEvent backend received a foreign token".into()),
        }
    }

    fn press_button(&self, button: u8) -> Result<(), String> {
        {
            let mut held = self.held.lock().unwrap();
            *held |= 1 << button;
        }
        let pos = self.cursor();
        let res = match button {
            0 => self.mouse_event(
                objc2_core_graphics::CGEventType::LeftMouseDown,
                pos,
                CGMouseButton::Left,
            ),
            2 => self.mouse_event(
                objc2_core_graphics::CGEventType::RightMouseDown,
                pos,
                CGMouseButton::Right,
            ),
            1 => self.mouse_event(
                objc2_core_graphics::CGEventType::OtherMouseDown,
                pos,
                CGMouseButton::Center,
            ),
            _ => Err("Unsupported mouse button".into()),
        };
        res
    }

    fn release_button(&self, button: u8) -> Result<(), String> {
        {
            let mut held = self.held.lock().unwrap();
            *held &= !(1 << button);
        }
        let pos = self.cursor();
        match button {
            0 => self.mouse_event(
                objc2_core_graphics::CGEventType::LeftMouseUp,
                pos,
                CGMouseButton::Left,
            ),
            2 => self.mouse_event(
                objc2_core_graphics::CGEventType::RightMouseUp,
                pos,
                CGMouseButton::Right,
            ),
            1 => self.mouse_event(
                objc2_core_graphics::CGEventType::OtherMouseUp,
                pos,
                CGMouseButton::Center,
            ),
            _ => Err("Unsupported mouse button".into()),
        }
    }

    fn mouse_move(&self, dx: i32, dy: i32) -> Result<(), String> {
        let held = *self.held.lock().unwrap();
        let pos = self.cursor();
        let new = CGPoint {
            x: pos.x + dx as f64,
            y: pos.y + dy as f64,
        };
        // While a button is held, macOS needs the Dragged event type.
        let ev_type = if held & 1 != 0 {
            objc2_core_graphics::CGEventType::LeftMouseDragged
        } else if held & 4 != 0 {
            objc2_core_graphics::CGEventType::RightMouseDragged
        } else if held & 2 != 0 {
            objc2_core_graphics::CGEventType::OtherMouseDragged
        } else {
            objc2_core_graphics::CGEventType::MouseMoved
        };
        let button = if held & 1 != 0 {
            CGMouseButton::Left
        } else if held & 4 != 0 {
            CGMouseButton::Right
        } else {
            CGMouseButton::Center
        };
        self.mouse_event(ev_type, new, button)
    }

    fn scroll(&self, dx: i32, dy: i32) -> Result<(), String> {
        const SCALE: i32 = 10;
        let ev = CGEvent::new_scroll_wheel_event2(
            None,
            CGScrollEventUnit::Pixel,
            2,
            dy.clamp(-10000, 10000) * SCALE,
            dx.clamp(-10000, 10000) * SCALE,
            0,
        );
        match ev {
            Some(ev) => self.post(&ev),
            None => Err("CGEventCreateScrollWheelEvent failed".into()),
        }
    }

    fn type_text(&self, text: &str) -> Result<(), String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        for chunk in units.chunks(20) {
            let mut buf: Vec<u16> = chunk.to_vec();
            if buf.len() < 20 {
                // pad with NUL to the fixed 20-unit layout Apple expects
                buf.resize(20, 0);
            }
            for down in [true, false] {
                let ev = CGEvent::new_keyboard_event(None, 0, down);
                let Some(ev) = ev else {
                    return Err("CGEventCreateKeyboardEvent failed".into());
                };
                unsafe {
                    CGEvent::keyboard_set_unicode_string(
                        Some(&ev),
                        chunk.len() as u64,
                        buf.as_ptr(),
                    );
                }
                self.post(&ev)?;
            }
        }
        Ok(())
    }
}
