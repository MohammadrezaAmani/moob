"""Pairing URL and clipboard delivery."""
from __future__ import annotations

import base64
from urllib.parse import parse_qs, urlsplit

from moob.config import Config
from moob.pairing import advertised_host, pairing_url


def test_pairing_url_roundtrip():
    cfg = Config(host='0.0.0.0', port=8765, advertise_host='192.168.1.5', resolved_token='tok123')
    url = pairing_url(cfg, tls=False)
    parts = urlsplit(url)
    assert parts.scheme == 'http' and parts.netloc == '192.168.1.5:8765'
    q = parse_qs(parts.fragment)
    assert q['endpoint'] == ['ws://192.168.1.5:8765']
    assert q['token'] == ['tok123']


def test_pairing_url_tls_and_default_port():
    cfg = Config(host='0.0.0.0', port=443, advertise_host='pc.lan', resolved_token='x')
    url = pairing_url(cfg, tls=True)
    parts = urlsplit(url)
    assert parts.scheme == 'https' and parts.netloc == 'pc.lan'
    q = parse_qs(parts.fragment)
    assert q['endpoint'] == ['wss://pc.lan']


def test_pairing_url_ipv6_brackets():
    cfg = Config(host='::', port=9000, advertise_host='fd00::42', resolved_token='x')
    url = pairing_url(cfg, tls=False)
    assert '[fd00::42]:9000' in url


def test_advertised_host_from_config():
    cfg = Config(host='10.0.0.9', advertise_host=None, resolved_token='x')
    assert advertised_host(cfg) == '10.0.0.9'
    cfg2 = Config(host='10.0.0.9', advertise_host='example.lan', resolved_token='x')
    assert advertised_host(cfg2) == 'example.lan'


def test_token_encoded():
    cfg = Config(host='h', port=1, advertise_host='h', resolved_token='a b&c')
    url = pairing_url(cfg, tls=False)
    assert 'token=a+b%26c' in url


# --------------------------------------------------------------------------- #
# clipboard
# --------------------------------------------------------------------------- #
def _capture_calls(monkeypatch):
    calls = []

    def fake_run(cmd, *, input=None, **kwargs):
        calls.append((cmd, input))
        return None

    import subprocess as sp

    monkeypatch.setattr(sp, 'run', fake_run)
    return calls


def test_clipboard_wayland(monkeypatch):
    from moob import clipboard

    monkeypatch.setenv('WAYLAND_DISPLAY', 'wayland-0')
    monkeypatch.setattr('shutil.which', lambda t: '/usr/bin/wl-copy' if t == 'wl-copy' else None)
    calls = _capture_calls(monkeypatch)
    clipboard.copy_unicode('سلام دنیا')
    assert calls[0][0][0] == 'wl-copy'
    assert calls[0][1] == 'سلام دنیا'.encode()


def test_clipboard_xclip_fallback(monkeypatch):
    from moob import clipboard

    monkeypatch.delenv('WAYLAND_DISPLAY', raising=False)
    monkeypatch.setattr('shutil.which', lambda t: '/usr/bin/xclip' if t == 'xclip' else None)
    calls = _capture_calls(monkeypatch)
    clipboard.copy_unicode('hi')
    assert calls[0][0][:3] == ['xclip', '-selection', 'clipboard']


def test_clipboard_windows_base64(monkeypatch):
    from moob import clipboard

    monkeypatch.setattr('platform.system', lambda: 'Windows')
    monkeypatch.setattr('shutil.which', lambda t: '/usr/bin/xclip' if t == 'xclip' else None)
    calls = _capture_calls(monkeypatch)
    text = 'متنی با emoji ✓'
    clipboard.copy_unicode(text)
    cmd, data = calls[0]
    assert cmd[0] == 'powershell.exe'
    assert base64.b64decode(data).decode('utf-8') == text


def test_clipboard_missing_tools_error(monkeypatch):
    from moob import clipboard

    monkeypatch.delenv('WAYLAND_DISPLAY', raising=False)
    monkeypatch.setattr('shutil.which', lambda t: None)
    try:
        clipboard.copy_unicode('x')
        raise AssertionError('should raise')
    except clipboard.ClipboardError as exc:
        assert 'wl-clipboard' in str(exc) or 'xclip' in str(exc)
