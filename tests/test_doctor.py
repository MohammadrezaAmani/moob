"""Doctor: OS detection, package manager hints and install commands."""
from __future__ import annotations

from pathlib import Path

from moob.config import Config
from moob.doctor import Doctor, detect_os, install_command, read_os_release


def test_read_os_release(tmp_path: Path):
    p = tmp_path / 'os-release'
    p.write_text('NAME="Fedora Linux"\nVERSION="41"\nID=fedora\nID_LIKE="rhel centos"\n')
    rel = read_os_release(str(p))
    assert rel['ID'] == 'fedora'
    assert rel['NAME'] == 'Fedora Linux'
    assert rel['ID_LIKE'] == 'rhel centos'


def test_detect_fedora_uses_dnf(tmp_path: Path):
    p = tmp_path / 'os-release'
    p.write_text('ID=fedora\nNAME="Fedora Linux"\nVERSION_ID=41\n')
    info = detect_os(os_release_path=str(p))
    assert info.system == 'Linux'
    assert info.manager == 'dnf'
    assert info.distro_id == 'fedora'


def test_detect_id_like_fallback(tmp_path: Path):
    p = tmp_path / 'os-release'
    p.write_text('ID=nobara\nID_LIKE="fedora rhel"\n')
    info = detect_os(os_release_path=str(p))
    assert info.manager == 'dnf'


def test_detect_arch_uses_pacman(tmp_path: Path):
    p = tmp_path / 'os-release'
    p.write_text('ID=arch\n')
    assert detect_os(os_release_path=str(p)).manager == 'pacman'


def test_install_command_formats():
    assert install_command('dnf', ['a', 'b']) == 'sudo dnf install a b'
    assert install_command('apt', ['x']) == 'sudo apt install x'
    assert install_command('pacman', ['y']) == 'sudo pacman -S --needed y'


def _doctor(tmp_path: Path, *, which, environ=None):
    p = tmp_path / 'os-release'
    p.write_text('ID=fedora\nNAME="Fedora Linux"\nVERSION_ID=41\n')
    return Doctor(Config(), which=which, environ=environ or {},
                  os_release_path=str(p))


def test_fix_for_fedora_tools(tmp_path: Path):
    doc = _doctor(tmp_path, which=lambda t: '/bin/' + t)
    assert doc.fix_for(['pactl']) == 'sudo dnf install pulseaudio-utils'
    assert doc.fix_for(['wl-copy', 'xclip']) == 'sudo dnf install wl-clipboard xclip'


def test_pulse_check_reports_missing_with_command(tmp_path: Path):
    doc = _doctor(tmp_path, which=lambda t: None)
    checks = doc.check_pulse()
    missing = [c for c in checks if c.id == 'pulse-tools']
    assert missing and missing[0].status == 'missing'
    assert 'sudo dnf install pulseaudio-utils' in missing[0].fix


def test_pulse_check_ok_when_tools_and_server(tmp_path: Path, monkeypatch):
    import subprocess

    monkeypatch.setattr(subprocess, 'check_output',
                        lambda *a, **k: b'Server Name: PipeWire-1')
    doc = _doctor(tmp_path, which=lambda t: '/bin/' + t)
    checks = doc.check_pulse()
    assert all(c.ok() for c in checks)
    assert any(c.detail == 'PipeWire-1' for c in checks)


def test_session_check(tmp_path: Path):
    ok = _doctor(tmp_path, which=lambda t: '/bin/' + t, environ={'XDG_SESSION_TYPE': 'wayland'})
    assert ok.check_session().status == 'ok'
    headless = _doctor(tmp_path, which=lambda t: '/bin/' + t, environ={})
    assert headless.check_session().status == 'missing'


def test_report_mentions_all_missing(tmp_path: Path):
    doc = _doctor(tmp_path, which=lambda t: None)
    text = doc.report()
    assert 'moob' in text
    assert '[FAIL]' in text
    assert 'sudo dnf install' in text


def test_doctor_json_has_structure(tmp_path: Path):
    doc = _doctor(tmp_path, which=lambda t: '/bin/' + t)
    payload = doc.to_json()
    import json

    data = json.loads(payload)
    assert data['package_manager'] == 'dnf'
    assert isinstance(data['checks'], list) and data['checks']
    assert {'id', 'status', 'fix'} <= set(data['checks'][0])
