"""Input injection backends: Linux uinput (Wayland/X11), pynput (X11/macOS/Windows).

The backend receives opaque *tokens* from :mod:`moob.keymap`-driven
resolution, tracks nothing itself; the WebSocket session owns held keys/buttons.
"""
from __future__ import annotations

import os
import platform
import shutil
from dataclasses import dataclass, field
from typing import Any, Protocol

from .keymap import CHARS, MAC_VK, NAMES, WIN_VK, XKEYSYMS, linux_key_name

BUTTONS = ('left', 'middle', 'right')


@dataclass
class BackendMessage:
    """Diagnostic printed by doctor / startup system check."""

    level: str  # 'error' | 'warn' | 'info'
    text: str
    fix: str | None = None  # exact copy-paste command for the detected system


class InputBackend(Protocol):
    name: str

    def key(self, code: str) -> Any: ...
    def press(self, token: Any, repeat: bool = False) -> None: ...
    def release(self, token: Any) -> None: ...
    def button(self, name: str) -> Any: ...
    def press_button(self, token: Any) -> None: ...
    def release_button(self, token: Any) -> None: ...
    def move(self, dx: int, dy: int) -> None: ...
    def scroll(self, dx: int, dy: int) -> None: ...
    def type_text(self, text: str) -> None: ...


class UinputBackend:
    """Linux virtual kernel input device. Works on Wayland and X11."""

    name = 'uinput'

    def __init__(self) -> None:
        import evdev
        from evdev import ecodes as E

        caps = {
            E.EV_KEY: list({v for k, v in E.ecodes.items()
                            if isinstance(v, int) and k.startswith('KEY_') and 0 < v <= E.KEY_MAX})
                      + [E.BTN_LEFT, E.BTN_RIGHT, E.BTN_MIDDLE],
            E.EV_REL: [E.REL_X, E.REL_Y, E.REL_WHEEL, E.REL_HWHEEL],
        }
        self.ui = evdev.UInput(caps, name='Moob Remote', bustype=E.BUS_USB)
        self.E = E

    def close(self) -> None:
        try:
            self.ui.close()
        except Exception:
            pass

    def key(self, code: str) -> Any:
        name = linux_key_name(code)
        value = getattr(self.E, 'KEY_' + str(name), None) if name else None
        if isinstance(value, int):
            return value
        raise ValueError(f'Unsupported uinput key: {code}')

    def press(self, token: Any, repeat: bool = False) -> None:
        self.ui.write(self.E.EV_KEY, token, 2 if repeat else 1)
        self.ui.syn()

    def release(self, token: Any) -> None:
        self.ui.write(self.E.EV_KEY, token, 0)
        self.ui.syn()

    def button(self, name: str) -> Any:
        if name not in BUTTONS:
            raise ValueError(f'Unsupported mouse button: {name}')
        return getattr(self.E, 'BTN_' + name.upper())

    def press_button(self, token: Any) -> None:
        self.press(token)

    def release_button(self, token: Any) -> None:
        self.release(token)

    def move(self, dx: int, dy: int) -> None:
        self.ui.write(self.E.EV_REL, self.E.REL_X, int(dx))
        self.ui.write(self.E.EV_REL, self.E.REL_Y, int(dy))
        self.ui.syn()

    def scroll(self, dx: int, dy: int) -> None:
        self.ui.write(self.E.EV_REL, self.E.REL_HWHEEL, int(dx))
        self.ui.write(self.E.EV_REL, self.E.REL_WHEEL, int(dy))
        self.ui.syn()

    def type_text(self, text: str) -> None:
        raise ValueError('Unicode typing unavailable in uinput; use paste mode')


class PynputBackend:
    """pynput backend with an optional python-xlib XTEST fast path on Linux."""

    def __init__(self) -> None:
        from pynput import keyboard, mouse

        self.keyboard_mod = keyboard
        self.mouse_mod = mouse
        self.kb = keyboard.Controller()
        self.ms = mouse.Controller()
        self.os_name = platform.system()
        self.xdisplay: Any = None
        self.xtest: Any = None
        self.X: Any = None
        self.ecodes: Any = None
        if self.os_name == 'Linux':
            try:
                from evdev import ecodes as E
                from Xlib import X, display
                from Xlib.ext import xtest

                xdisplay = display.Display()
                if not xdisplay.has_extension('XTEST'):
                    xdisplay.close()
                else:
                    self.xdisplay, self.xtest, self.X, self.ecodes = xdisplay, xtest, X, E
            except Exception:
                pass

    @property
    def name(self) -> str:
        return 'XTest' if self.xdisplay is not None else 'pynput'

    # ---- keys -----------------------------------------------------------
    def key(self, code: str) -> Any:
        if self.xdisplay is not None:
            name = linux_key_name(code)
            value = getattr(self.ecodes, 'KEY_' + str(name), None) if name else None
            if isinstance(value, int) and 8 <= value + 8 <= 255:
                return ('x11', value + 8)
        K = self.keyboard_mod.Key
        if code in NAMES and hasattr(K, NAMES[code]):
            return getattr(K, NAMES[code])
        if code.startswith('F') and code[1:].isdigit() and hasattr(K, code.lower()):
            return getattr(K, code.lower())
        if self.os_name == 'Windows' and code in WIN_VK:
            return self.keyboard_mod.KeyCode.from_vk(WIN_VK[code])
        if self.os_name == 'Darwin' and code in MAC_VK:
            return self.keyboard_mod.KeyCode.from_vk(MAC_VK[code])
        if self.os_name == 'Linux' and code in XKEYSYMS:
            from Xlib import XK

            symbol = XKEYSYMS[code]
            if symbol.startswith('XF86_'):
                try:
                    XK.load_keysym_group('xf86')
                except Exception:
                    pass
            value = XK.string_to_keysym(symbol)
            if value:
                return self.keyboard_mod.KeyCode.from_vk(value)
        if code.startswith('Key') and len(code) == 4 and code[-1] in 'ABCDEFGHIJKLMNOPQRSTUVWXYZ':
            return self.keyboard_mod.KeyCode.from_char(code[-1].lower())
        if code.startswith('Digit') and len(code) == 6 and code[-1].isdigit():
            return self.keyboard_mod.KeyCode.from_char(code[-1])
        if code in CHARS:
            return self.keyboard_mod.KeyCode.from_char(CHARS[code])
        raise ValueError(f'Unsupported key on {self.os_name}: {code}')

    def press(self, token: Any, repeat: bool = False) -> None:
        if isinstance(token, tuple) and token[0] == 'x11':
            if repeat:
                self.xtest.fake_input(self.xdisplay, self.X.KeyRelease, token[1])
            self.xtest.fake_input(self.xdisplay, self.X.KeyPress, token[1])
            self.xdisplay.sync()
        else:
            self.kb.press(token)

    def release(self, token: Any) -> None:
        if isinstance(token, tuple) and token[0] == 'x11':
            self.xtest.fake_input(self.xdisplay, self.X.KeyRelease, token[1])
            self.xdisplay.sync()
        else:
            self.kb.release(token)

    # ---- mouse ----------------------------------------------------------
    def button(self, name: str) -> Any:
        if name not in BUTTONS:
            raise ValueError(f'Unsupported mouse button: {name}')
        return getattr(self.mouse_mod.Button, name)

    def press_button(self, token: Any) -> None:
        self.ms.press(token)

    def release_button(self, token: Any) -> None:
        self.ms.release(token)

    def move(self, dx: int, dy: int) -> None:
        if self.xdisplay is not None:
            # XTEST relative MotionNotify; avoids async position readback drift.
            self.xtest.fake_input(self.xdisplay, self.X.MotionNotify, detail=True, x=int(dx), y=int(dy))
            self.xdisplay.flush()
        else:
            self.ms.move(int(dx), int(dy))

    def scroll(self, dx: int, dy: int) -> None:
        self.ms.scroll(int(dx), int(dy))

    def type_text(self, text: str) -> None:
        self.kb.type(text)


@dataclass
class BackendChoice:
    backend: InputBackend | None = None
    name: str = 'none'
    messages: list[BackendMessage] = field(default_factory=list)


def on_wayland() -> bool:
    return os.environ.get('XDG_SESSION_TYPE') == 'wayland' or bool(os.environ.get('WAYLAND_DISPLAY'))


def create_backend(*, force_uinput: bool = False, force_x11: bool = False) -> BackendChoice:
    """Pick the best available injection backend for this system.

    Never raises: failures become BackendMessage items with exact fix commands,
    so doctor and the startup system check can tell the user what to install.
    """
    os_name = platform.system()
    messages: list[BackendMessage] = []
    if force_uinput and force_x11:
        return BackendChoice(messages=[BackendMessage('error', 'Choose either --uinput or --x11')])
    prefer_uinput = force_uinput or (os_name == 'Linux' and not force_x11 and on_wayland())

    if prefer_uinput:
        if os_name != 'Linux':
            return BackendChoice(messages=[BackendMessage('error', '--uinput is Linux only')])
        try:
            return BackendChoice(UinputBackend(), 'uinput')
        except Exception as exc:
            detail = str(exc).splitlines()[0] if str(exc) else exc.__class__.__name__
            has_dev = os.path.exists('/dev/uinput')
            if not has_dev:
                fix = 'sudo modprobe uinput'
            elif not os.access('/dev/uinput', os.W_OK):
                fix = (
                    f'sudo setfacl -m u:{os.environ.get("USER", "$USER")}:rw /dev/uinput  '
                    '# temporary fix (needs "acl" package)\n'
                    '# permanent: create udev rule + input group, then re-login:\n'
                    'sudo sh -c \'echo "KERNEL==\\"uinput\\", MODE=\\"0660\\", GROUP=\\"input\\""'
                    ' > /etc/udev/rules.d/99-moob-uinput.rules\'\n'
                    'sudo usermod -aG input $USER'
                )
            else:
                fix = None
            messages.append(BackendMessage(
                'error', f'uinput unavailable: {detail}', fix))
            if not force_uinput:
                # Wayland was auto-detected but uinput failed; try pynput/XWayland.
                messages.append(BackendMessage(
                    'warn', 'Wayland detected without /dev/uinput access; XWayland apps may still work through the X11 backend'))
                return _try_pynput(os_name, messages)
            return BackendChoice(messages=messages)

    return _try_pynput(os_name, messages)


def _try_pynput(os_name: str, messages: list[BackendMessage]) -> BackendChoice:
    if os_name == 'Linux' and not os.environ.get('DISPLAY'):
        messages.append(BackendMessage(
            'error', 'No graphical session (DISPLAY is unset): cannot inject input',
            'Run inside your desktop session, or set up uinput for headless systems'))
        return BackendChoice(messages=messages)
    try:
        backend = PynputBackend()
    except Exception as exc:
        detail = str(exc).splitlines()[0] if str(exc) else exc.__class__.__name__
        if os_name == 'Darwin':
            messages.append(BackendMessage(
                'error', f'pynput unavailable: {detail}',
                'System Settings > Privacy & Security > Accessibility > allow your terminal app'))
        elif os_name == 'Linux':
            messages.append(BackendMessage(
                'error', f'pynput/X11 unavailable: {detail}',
                'Install a graphical session (X11) or use Wayland with uinput'))
        else:
            messages.append(BackendMessage('error', f'pynput unavailable: {detail}'))
        return BackendChoice(messages=messages)
    return BackendChoice(backend, backend.name, messages)


def supported_codes(backend: InputBackend) -> set[str]:
    """All client codes this backend can currently inject (used by doctor)."""
    from .keymap import CLIENT_CODES

    ok: set[str] = set()
    for code in CLIENT_CODES:
        try:
            backend.key(code)
        except Exception:
            continue
        ok.add(code)
    return ok


def uinput_fix_commands() -> list[str]:
    """Exact Fedora/Debian-style commands to enable /dev/uinput for this user."""
    user = os.environ.get('USER') or '$USER'
    cmds = ['sudo modprobe uinput']
    if not shutil.which('setfacl'):
        cmds.insert(0, '# dnf/apt: install "acl" first if setfacl is missing')
    cmds.append(f'sudo setfacl -m u:{user}:rw /dev/uinput   # temporary (lost after reboot)')
    cmds.append(
        'sudo sh -c \'echo "KERNEL==\\"uinput\\", MODE=\\"0660\\", GROUP=\\"input\\""'
        ' > /etc/udev/rules.d/99-moob-uinput.rules\''
    )
    cmds.append('sudo usermod -aG input $USER   # then log out and back in')
    return cmds
