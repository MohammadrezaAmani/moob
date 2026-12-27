"""Key mapping tables.

Maps ``KeyboardEvent.code`` names sent by the web client to uinput/evdev codes,
X11 keysyms/keycodes, Windows virtual keys and macOS key codes. The tables are
layout independent: the *destination* system layout decides which character a
physical code produces, exactly like a hardware keyboard.
"""
from __future__ import annotations

# Physical key names shared by the pynput backends (Linux X11, macOS, Windows).
NAMES: dict[str, str] = {
    'Escape': 'esc', 'Backspace': 'backspace', 'Tab': 'tab', 'CapsLock': 'caps_lock',
    'Enter': 'enter', 'Space': 'space', 'ShiftLeft': 'shift_l', 'ShiftRight': 'shift_r',
    'ControlLeft': 'ctrl_l', 'ControlRight': 'ctrl_r', 'AltLeft': 'alt_l', 'AltRight': 'alt_r',
    'MetaLeft': 'cmd_l', 'MetaRight': 'cmd_r', 'ContextMenu': 'menu',
    'Insert': 'insert', 'Delete': 'delete', 'Home': 'home', 'End': 'end',
    'PageUp': 'page_up', 'PageDown': 'page_down',
    'ArrowUp': 'up', 'ArrowDown': 'down', 'ArrowLeft': 'left', 'ArrowRight': 'right',
    'PrintScreen': 'print_screen', 'ScrollLock': 'scroll_lock', 'Pause': 'pause',
    'NumLock': 'num_lock', 'MediaPlayPause': 'media_play_pause',
    'MediaTrackNext': 'media_next', 'MediaTrackPrevious': 'media_previous',
    'AudioVolumeUp': 'media_volume_up', 'AudioVolumeDown': 'media_volume_down',
    'AudioVolumeMute': 'media_volume_mute',
}

# US-layout characters for punctuation codes (destination layout still applies).
CHARS: dict[str, str] = {
    'Backquote': '`', 'Minus': '-', 'Equal': '=', 'BracketLeft': '[', 'BracketRight': ']',
    'Backslash': '\\', 'Semicolon': ';', 'Quote': "'", 'Comma': ',', 'Period': '.',
    'Slash': '/', 'IntlBackslash': '\\',
}

# Windows virtual key codes.
WIN_VK: dict[str, int] = {
    'NumpadAdd': 0x6B, 'NumpadSubtract': 0x6D, 'NumpadMultiply': 0x6A, 'NumpadDivide': 0x6F,
    'NumpadDecimal': 0x6E, 'NumpadEnter': 0x0D, 'NumpadComma': 0x6C, 'NumpadEqual': 0x92,
    'MediaStop': 0xB2, 'BrowserBack': 0xA6, 'BrowserForward': 0xA7, 'BrowserRefresh': 0xA8,
    'BrowserStop': 0xA9, 'BrowserSearch': 0xAA, 'BrowserFavorites': 0xAB, 'BrowserHome': 0xAC,
    'LaunchMail': 0xB4, 'MediaSelect': 0xB5, 'LaunchApp1': 0xB6, 'LaunchApp2': 0xB7,
    'IntlBackslash': 0xE2, 'Convert': 0x1C, 'NonConvert': 0x1D, 'KanaMode': 0x15,
    'Help': 0x2F, 'Select': 0x29,
}
WIN_VK.update({f'Numpad{i}': 0x60 + i for i in range(10)})
WIN_VK.update({f'F{i}': 0x70 + i - 1 for i in range(1, 25)})
WIN_VK.update({f'Key{chr(65 + i)}': 65 + i for i in range(26)})
WIN_VK.update({f'Digit{i}': 48 + i for i in range(10)})
WIN_VK.update(dict(zip(
    ['Backquote', 'Minus', 'Equal', 'BracketLeft', 'BracketRight', 'Backslash',
     'Semicolon', 'Quote', 'Comma', 'Period', 'Slash'],
    [0xC0, 0xBD, 0xBB, 0xDB, 0xDD, 0xDC, 0xBA, 0xDE, 0xBC, 0xBE, 0xBF], strict=False)))

# macOS virtual key codes (Carbon HIToolbox).
MAC_VK: dict[str, int] = {
    'Numpad0': 82, 'Numpad1': 83, 'Numpad2': 84, 'Numpad3': 85, 'Numpad4': 86, 'Numpad5': 87,
    'Numpad6': 88, 'Numpad7': 89, 'Numpad8': 91, 'Numpad9': 92, 'NumpadDecimal': 65,
    'NumpadMultiply': 67, 'NumpadAdd': 69, 'NumpadClear': 71, 'NumpadDivide': 75,
    'NumpadEnter': 76, 'NumpadSubtract': 78, 'NumpadEqual': 81,
    'IntlBackslash': 10, 'IntlYen': 93, 'IntlRo': 94, 'NumpadComma': 95,
}
MAC_VK.update(dict(zip(('Key' + c for c in 'ASDFHGZXCVBQWERYTMOU IPLJKN'.replace(' ', '')),
                       [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 46, 31, 32, 34, 35, 37, 38, 40, 45], strict=False)))
MAC_VK.update(dict(zip(
    ['Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8', 'Digit9',
     'Digit0', 'Minus', 'Equal', 'BracketLeft', 'BracketRight', 'Backslash', 'Semicolon',
     'Quote', 'Comma', 'Period', 'Slash', 'Backquote'],
    [18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24, 33, 30, 42, 41, 39, 43, 47, 44, 50], strict=False)))

# X11 keysyms for keys pynput does not name directly.
XKEYSYMS: dict[str, str] = {
    'NumpadDivide': 'KP_Divide', 'NumpadMultiply': 'KP_Multiply', 'NumpadSubtract': 'KP_Subtract',
    'NumpadAdd': 'KP_Add', 'NumpadEnter': 'KP_Enter', 'NumpadDecimal': 'KP_Decimal',
    'NumpadEqual': 'KP_Equal', 'NumpadComma': 'KP_Separator', 'NumpadClear': 'KP_Begin',
    'MediaStop': 'XF86_AudioStop', 'BrowserBack': 'XF86_Back', 'BrowserForward': 'XF86_Forward',
    'BrowserRefresh': 'XF86_Refresh', 'BrowserStop': 'XF86_Stop', 'BrowserSearch': 'XF86_Search',
    'BrowserFavorites': 'XF86_Favorites', 'BrowserHome': 'XF86_HomePage', 'LaunchMail': 'XF86_Mail',
    'MediaSelect': 'XF86_AudioMedia', 'LaunchApp1': 'XF86_Launch1', 'LaunchApp2': 'XF86_Launch2',
    'BrightnessUp': 'XF86_MonBrightnessUp', 'BrightnessDown': 'XF86_MonBrightnessDown',
    'Eject': 'XF86_Eject', 'IntlYen': 'yen', 'Convert': 'Henkan', 'NonConvert': 'Muhenkan',
    'KanaMode': 'Kana_Lock', 'Help': 'Help', 'Undo': 'Undo', 'Redo': 'Redo', 'Find': 'Find',
    'Select': 'Select', 'Again': 'Redo', 'Copy': 'XF86_Copy', 'Cut': 'XF86_Cut', 'Paste': 'XF86_Paste',
}
XKEYSYMS.update({f'Numpad{i}': f'KP_{i}' for i in range(10)})
XKEYSYMS.update({f'F{i}': f'F{i}' for i in range(1, 25)})

# evdev code suffixes (Linux uinput / X11 keycode - 8).
LINUX_KEY: dict[str, str] = {
    'Escape': 'ESC', 'Backquote': 'GRAVE', 'Minus': 'MINUS', 'Equal': 'EQUAL',
    'Backspace': 'BACKSPACE', 'Tab': 'TAB', 'BracketLeft': 'LEFTBRACE',
    'BracketRight': 'RIGHTBRACE', 'Backslash': 'BACKSLASH', 'CapsLock': 'CAPSLOCK',
    'Semicolon': 'SEMICOLON', 'Quote': 'APOSTROPHE', 'Enter': 'ENTER',
    'ShiftLeft': 'LEFTSHIFT', 'ShiftRight': 'RIGHTSHIFT', 'ControlLeft': 'LEFTCTRL',
    'ControlRight': 'RIGHTCTRL', 'AltLeft': 'LEFTALT', 'AltRight': 'RIGHTALT',
    'MetaLeft': 'LEFTMETA', 'MetaRight': 'RIGHTMETA', 'ContextMenu': 'COMPOSE',
    'Space': 'SPACE', 'Comma': 'COMMA', 'Period': 'DOT', 'Slash': 'SLASH',
    'PrintScreen': 'SYSRQ', 'ScrollLock': 'SCROLLLOCK', 'Pause': 'PAUSE',
    'Insert': 'INSERT', 'Delete': 'DELETE', 'Home': 'HOME', 'End': 'END',
    'PageUp': 'PAGEUP', 'PageDown': 'PAGEDOWN', 'ArrowUp': 'UP', 'ArrowDown': 'DOWN',
    'ArrowLeft': 'LEFT', 'ArrowRight': 'RIGHT', 'NumLock': 'NUMLOCK',
    'NumpadAdd': 'KPPLUS', 'NumpadSubtract': 'KPMINUS', 'NumpadDivide': 'KPSLASH',
    'NumpadMultiply': 'KPASTERISK', 'NumpadDecimal': 'KPDOT', 'NumpadEnter': 'KPENTER',
    'NumpadEqual': 'KPEQUAL', 'NumpadComma': 'KPCOMMA',
    'AudioVolumeUp': 'VOLUMEUP', 'AudioVolumeDown': 'VOLUMEDOWN', 'AudioVolumeMute': 'MUTE',
    'MediaPlayPause': 'PLAYPAUSE', 'MediaTrackNext': 'NEXTSONG',
    'MediaTrackPrevious': 'PREVIOUSSONG', 'MediaStop': 'STOPCD',
    'BrightnessUp': 'BRIGHTNESSUP', 'BrightnessDown': 'BRIGHTNESSDOWN',
    'BrowserBack': 'BACK', 'BrowserForward': 'FORWARD', 'BrowserRefresh': 'REFRESH',
    'BrowserHome': 'HOMEPAGE', 'BrowserStop': 'STOP', 'BrowserSearch': 'SEARCH',
    'BrowserFavorites': 'BOOKMARKS', 'LaunchMail': 'MAIL', 'MediaSelect': 'MEDIA',
    'LaunchApp1': 'PROG1', 'LaunchApp2': 'PROG2', 'Eject': 'EJECTCD',
    'IntlBackslash': '102ND', 'IntlRo': 'RO', 'IntlYen': 'YEN', 'Convert': 'HENKAN',
    'NonConvert': 'MUHENKAN', 'KanaMode': 'KATAKANAHIRAGANA', 'Help': 'HELP',
    'Again': 'AGAIN', 'Undo': 'UNDO', 'Redo': 'REDO', 'Copy': 'COPY', 'Cut': 'CUT',
    'Paste': 'PASTE', 'Find': 'FIND', 'Open': 'OPEN', 'Props': 'PROPS', 'Select': 'SELECT',
    'Abort': 'CANCEL', 'Lang1': 'HANGEUL', 'Lang2': 'HANJA', 'Lang3': 'KATAKANA',
    'Lang4': 'HIRAGANA', 'Lang5': 'ZENKAKUHANKAKU', 'NumpadParenLeft': 'KPLEFTPAREN',
    'NumpadParenRight': 'KPRIGHTPAREN', 'NumpadBackspace': 'BACKSPACE', 'NumpadClear': 'CLEAR',
    'NumpadClearEntry': 'CLEAR', 'NumpadStar': 'KPASTERISK', 'NumpadHash': 'NUMERIC_POUND',
}


def linux_key_name(code: str) -> str | None:
    """Return the evdev KEY_* suffix for a KeyboardEvent.code, or None."""
    name = LINUX_KEY.get(code)
    if code.startswith('Key') and len(code) == 4:
        name = code[-1]
    elif code.startswith('Digit') and len(code) == 6:
        name = code[-1]
    elif code.startswith('Numpad') and len(code) == 7 and code[-1].isdigit():
        name = 'KP' + code[-1]
    elif code.startswith('F') and code[1:].isdigit():
        name = code
    return name


#: Every code the bundled web client can send. Used by tests and doctor.
CLIENT_CODES: tuple[str, ...] = (
    *(f'Key{chr(65 + i)}' for i in range(26)),
    *(f'Digit{i}' for i in range(10)),
    *(f'F{i}' for i in range(1, 25)),
    *(f'Numpad{i}' for i in range(10)),
    'NumpadAdd', 'NumpadSubtract', 'NumpadMultiply', 'NumpadDivide', 'NumpadDecimal',
    'NumpadEnter', 'NumpadEqual', 'NumpadComma', 'NumpadClear', 'NumpadParenLeft',
    'NumpadParenRight', 'NumpadBackspace', 'NumpadClearEntry', 'NumpadStar', 'NumpadHash',
    'Escape', 'Backquote', 'Minus', 'Equal', 'Backspace', 'Tab', 'BracketLeft',
    'BracketRight', 'Backslash', 'CapsLock', 'Semicolon', 'Quote', 'Enter', 'Space',
    'ShiftLeft', 'ShiftRight', 'ControlLeft', 'ControlRight', 'AltLeft', 'AltRight',
    'MetaLeft', 'MetaRight', 'ContextMenu', 'Insert', 'Delete', 'Home', 'End',
    'PageUp', 'PageDown', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
    'PrintScreen', 'ScrollLock', 'Pause', 'NumLock', 'IntlBackslash', 'IntlYen', 'IntlRo',
    'Convert', 'NonConvert', 'KanaMode', 'Help', 'Select', 'Again', 'Undo', 'Redo',
    'Copy', 'Cut', 'Paste', 'Find', 'Open', 'Props', 'Abort', 'Lang1', 'Lang2', 'Lang3',
    'Lang4', 'Lang5', 'Eject', 'LaunchMail', 'LaunchApp1', 'LaunchApp2',
    'BrowserBack', 'BrowserForward', 'BrowserRefresh', 'BrowserStop', 'BrowserSearch',
    'BrowserFavorites', 'BrowserHome', 'MediaPlayPause', 'MediaStop', 'MediaTrackNext',
    'MediaTrackPrevious', 'MediaSelect', 'AudioVolumeUp', 'AudioVolumeDown',
    'AudioVolumeMute', 'BrightnessUp', 'BrightnessDown',
)
