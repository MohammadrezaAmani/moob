"""CLI parsing, subcommand dispatch and list-audio path."""
from __future__ import annotations

import pytest

from moob import __version__
from moob.cli import _parse, build_parser, main


def test_flags_without_subcommand_become_serve():
    args = _parse(['--host', '0.0.0.0', '--virtual-mic'])
    assert args.command == 'serve'
    assert args.host == '0.0.0.0'
    assert args.virtual_mic is True
    assert args.port == 8765


def test_empty_argv_serves_with_defaults():
    args = _parse([])
    assert args.command == 'serve'
    assert args.host == '127.0.0.1'
    assert args.uinput is False


def test_explicit_subcommands():
    assert _parse(['doctor']).command == 'doctor'
    assert _parse(['list-audio']).command == 'list-audio'
    assert _parse(['version']).command == 'version'
    assert _parse(['serve', '--port', '9000']).port == 9000


def test_wayland_auto_uinput(monkeypatch):
    monkeypatch.setenv('XDG_SESSION_TYPE', 'wayland')
    args = _parse(['serve', '--host', '0.0.0.0'])
    args = _validate_wrapper(args)
    assert args.uinput is True


def _validate_wrapper(args):
    from moob.cli import _validate

    _validate(args, build_parser())
    return args


def test_version_flag(capsys):
    with pytest.raises(SystemExit) as exc:
        _parse(['--version'])
    assert exc.value.code == 0
    out = capsys.readouterr().out
    assert __version__ in out


def test_main_version_subcommand(capsys):
    assert main(['version']) == 0
    assert __version__ in capsys.readouterr().out


def test_list_audio_without_pactl_prints_hint(monkeypatch, capsys):
    import sys

    monkeypatch.setattr('shutil.which', lambda t: None)
    monkeypatch.setitem(sys.modules, 'sounddevice', None)  # import sounddevice -> ImportError
    code = main(['list-audio'])
    out = capsys.readouterr().out
    assert code == 1
    assert 'pulseaudio-utils' in out


def test_list_audio_with_pactl(monkeypatch, capsys):
    monkeypatch.setattr('shutil.which', lambda t: '/usr/bin/' + t)
    monkeypatch.setattr('subprocess.check_output',
                        lambda *a, **k: b'0\tsink\tPipeWire\n')
    monkeypatch.setattr('moob.audio.pulse', lambda *a: 'sink')
    assert main(['list-audio']) == 0
    out = capsys.readouterr().out
    assert 'Default sink: sink' in out
    assert 'Sources' in out


def test_serve_without_graphical_session_exits_2(monkeypatch, capsys):
    """Headless CI: no X and no uinput -> startup check must abort with a hint."""
    monkeypatch.setenv('XDG_SESSION_TYPE', 'tty')
    monkeypatch.delenv('DISPLAY', raising=False)
    monkeypatch.delenv('WAYLAND_DISPLAY', raising=False)
    code = main(['serve', '--host', '127.0.0.1'])
    out = capsys.readouterr().out
    assert code == 2
    assert 'doctor' in out


def test_doctor_json(monkeypatch, capsys):
    monkeypatch.setattr('shutil.which', lambda t: None)
    code = main(['doctor', '--json'])
    assert code == 0
    import json

    data = json.loads(capsys.readouterr().out)
    assert 'checks' in data and 'package_manager' in data


def test_conflicting_flags_error(monkeypatch, capsys):
    monkeypatch.setattr('platform.system', lambda: 'Linux')
    with pytest.raises(SystemExit):
        _parse(['serve', '--uinput', '--x11'])
        main(['serve', '--uinput', '--x11'])


def test_token_empty_rejected(monkeypatch):
    monkeypatch.setattr('platform.system', lambda: 'Linux')
    with pytest.raises(SystemExit):
        _validate_wrapper(_parse(['serve', '--token', '']))
