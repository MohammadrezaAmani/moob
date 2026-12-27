//! Keymap and fnmatch translation tests.

use moob::input::keymap;

#[test]
fn linux_key_name_patterns() {
    assert_eq!(keymap::linux_key_name("KeyA").as_deref(), Some("A"));
    assert_eq!(keymap::linux_key_name("Digit5").as_deref(), Some("5"));
    assert_eq!(keymap::linux_key_name("Numpad7").as_deref(), Some("KP7"));
    assert_eq!(keymap::linux_key_name("F12").as_deref(), Some("F12"));
    assert_eq!(keymap::linux_key_name("Escape").as_deref(), Some("ESC"));
    assert_eq!(
        keymap::linux_key_name("MediaPlayPause").as_deref(),
        Some("PLAYPAUSE")
    );
    assert_eq!(keymap::linux_key_name("Whatever"), None);
}

#[test]
fn every_client_code_maps_to_an_evdev_code() {
    for code in keymap::CLIENT_CODES {
        let suffix = keymap::linux_key_name(code);
        let suffix = suffix.unwrap_or_else(|| panic!("no evdev name for {code}"));
        let value = keymap::evdev_code(&suffix);
        assert!(value.is_some(), "no evdev code for {code} ({suffix})");
    }
}

#[test]
fn evdev_codes_match_kernel_values() {
    // spot checks against linux/input-event-codes.h
    assert_eq!(keymap::evdev_code("ESC"), Some(1));
    assert_eq!(keymap::evdev_code("A"), Some(30));
    assert_eq!(keymap::evdev_code("PLAYPAUSE"), Some(164));
    assert_eq!(keymap::evdev_code("LEFTMETA"), Some(125));
    assert_eq!(keymap::evdev_code("BTN_LEFT"), Some(272));
    assert_eq!(keymap::evdev_code("SELECT"), Some(353));
}

#[test]
fn keysym_values_cover_the_x11_syms_table() {
    for (_, name) in keymap::XKEYSYMS {
        assert!(
            keymap::keysym_value(name).is_some(),
            "missing numeric keysym for {name}"
        );
    }
}

#[test]
fn fnmatch_translate_matches_like_python() {
    // python: fnmatch.translate('*.txt') -> '(?s:.*)\\Z'
    for (pat, name, expect) in [
        ("*.txt", "a.txt", true),
        ("*.txt", "a.txt/b", false),
        ("*.txt", "a.txto", false),
        ("file?.py", "file1.py", true),
        ("file?.py", "file12.py", false),
        ("[abc]*", "b_x", true),
        ("[!abc]*", "b_x", false),
        ("*", "", true),
        ("سلام*", "سلامدنیا", true),
    ] {
        let rx = regex::Regex::new(&moob::files::search::fnmatch_to_regex(pat)).unwrap();
        assert_eq!(rx.is_match(name), expect, "pat={pat} name={name}");
    }
}

#[test]
fn client_codes_are_unique() {
    let mut seen = std::collections::HashSet::new();
    for code in keymap::CLIENT_CODES {
        assert!(seen.insert(code), "duplicate client code {code}");
    }
}
