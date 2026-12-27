"""Key map coverage: every client code must inject on every Linux backend path."""
from __future__ import annotations

import sys

import pytest

from moob.keymap import (
    CHARS,
    CLIENT_CODES,
    MAC_VK,
    NAMES,
    WIN_VK,
    XKEYSYMS,
    linux_key_name,
)

linux_only = pytest.mark.skipif(sys.platform != 'linux', reason='evdev tables are Linux specific')


@linux_only
def test_every_client_code_has_evdev_name():
    from evdev import ecodes as E

    missing = []
    for code in CLIENT_CODES:
        name = linux_key_name(code)
        if not name:
            missing.append(code)
            continue
        value = getattr(E, 'KEY_' + name, None)
        if not isinstance(value, int):
            missing.append(f'{code}->{name}')
    assert not missing, missing


@linux_only
def test_x11_keycode_range_for_common_keys():
    """XTEST path needs keycode+8 in 8..255 for normal keys."""
    from evdev import ecodes as E

    for code in ('KeyA', 'Digit1', 'Enter', 'Escape', 'F12', 'Numpad5', 'MediaPlayPause',
                  'AudioVolumeUp', 'ArrowLeft', 'Space'):
        value = getattr(E, 'KEY_' + str(linux_key_name(code)))
        assert 8 <= value + 8 <= 255, code


def test_names_and_chars_tables():
    assert NAMES['MediaPlayPause'] == 'media_play_pause'
    assert NAMES['MetaLeft'] == 'cmd_l'
    assert CHARS['Backquote'] == '`'
    assert CHARS['Slash'] == '/'
    assert XKEYSYMS['BrightnessUp'] == 'XF86_MonBrightnessUp'
    assert XKEYSYMS['MediaSelect'] == 'XF86_AudioMedia'


def test_win_and_mac_vk_tables():
    assert WIN_VK['KeyA'] == 65
    assert WIN_VK['Digit0'] == 48
    assert WIN_VK['F1'] == 0x70
    assert WIN_VK['F24'] == 0x87
    assert WIN_VK['Numpad0'] == 0x60
    assert WIN_VK['MediaSelect'] == 0xB5
    assert MAC_VK['Numpad0'] == 82
    assert MAC_VK['Backquote'] == 50
    assert MAC_VK['KeyA'] == 0


def test_linux_key_name_families():
    assert linux_key_name('KeyZ') == 'Z'
    assert linux_key_name('Digit7') == '7'
    assert linux_key_name('Numpad9') == 'KP9'
    assert linux_key_name('F13') == 'F13'
    assert linux_key_name('Backquote') == 'GRAVE'
    assert linux_key_name('NumpadStar') == 'KPASTERISK'
    assert linux_key_name('NumpadHash') == 'NUMERIC_POUND'
    assert linux_key_name('NumpadBackspace') == 'BACKSPACE'
    assert linux_key_name('NumpadParenLeft') == 'KPLEFTPAREN'
    assert linux_key_name('NotACode') is None
