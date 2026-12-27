"""System doctor: detects the OS, checks every dependency the receiver needs,
and prints the exact install command for the detected package manager.

Run as ``moob doctor`` (or ``--json``). The server startup path uses
:func:`startup_check` so the receiver itself explains what is missing, per OS.
"""
from __future__ import annotations

import json
import os
import platform
import shutil
from dataclasses import dataclass, field

from . import __version__
from .config import Config

OK, WARN, MISS, INFO = 'ok', 'warn', 'missing', 'info'

# tool -> {package manager: package}
TOOL_PACKAGES: dict[str, dict[str, str]] = {
    'wl-copy': {'dnf': 'wl-clipboard', 'apt': 'wl-clipboard', 'pacman': 'wl-clipboard',
                'zypper': 'wl-clipboard', 'apk': 'wl-clipboard'},
    'xclip': {'dnf': 'xclip', 'apt': 'xclip', 'pacman': 'xclip', 'zypper': 'xclip', 'apk': 'xclip'},
    'xsel': {'dnf': 'xsel', 'apt': 'xsel', 'pacman': 'xsel', 'zypper': 'xsel', 'apk': 'xsel'},
    'pactl': {'dnf': 'pulseaudio-utils', 'apt': 'pulseaudio-utils', 'pacman': 'libpulse',
              'zypper': 'pulseaudio-utils', 'apk': 'pulseaudio-utils'},
    'paplay': {'dnf': 'pulseaudio-utils', 'apt': 'pulseaudio-utils', 'pacman': 'libpulse',
               'zypper': 'pulseaudio-utils', 'apk': 'pulseaudio-utils'},
    'parec': {'dnf': 'pulseaudio-utils', 'apt': 'pulseaudio-utils', 'pacman': 'libpulse',
              'zypper': 'pulseaudio-utils', 'apk': 'pulseaudio-utils'},
    'setfacl': {'dnf': 'acl', 'apt': 'acl', 'pacman': 'acl', 'zypper': 'acl', 'apk': 'acl'},
}

MANAGER_IDS: dict[str, set[str]] = {
    'dnf': {'fedora', 'rhel', 'centos', 'rocky', 'almalinux', 'nobara', 'korora'},
    'apt': {'debian', 'ubuntu', 'linuxmint', 'pop', 'kali', 'raspbian', 'deepin', 'neon', 'zorin'},
    'pacman': {'arch', 'manjaro', 'endeavouros', 'garuda', 'artix'},
    'zypper': {'opensuse-leap', 'opensuse-tumbleweed', 'opensuse', 'sles'},
    'apk': {'alpine', 'postmarketos'},
}

MANAGER_INSTALL: dict[str, str] = {
    'dnf': 'sudo dnf install {}',
    'apt': 'sudo apt install {}',
    'pacman': 'sudo pacman -S --needed {}',
    'zypper': 'sudo zypper install {}',
    'apk': 'sudo apk add {}',
}

UDEV_RULE = ('sudo sh -c \'echo "KERNEL==\\"uinput\\", MODE=\\"0660\\", GROUP=\\"input\\""'
             ' > /etc/udev/rules.d/99-moob-uinput.rules\'')


@dataclass
class Check:
    id: str
    title: str
    status: str  # ok | warn | missing | info
    detail: str = ''
    fix: str | None = None  # exact copy-paste command

    def ok(self) -> bool:
        return self.status in (OK, INFO)


@dataclass
class OsInfo:
    system: str
    distro_id: str = ''
    distro_name: str = ''
    version: str = ''
    manager: str = ''  # dnf/apt/pacman/zypper/apk/brew/none

    @property
    def label(self) -> str:
        if self.system != 'Linux':
            return self.system
        bits = [self.distro_name or self.distro_id, self.version]
        return ' '.join(b for b in bits if b)


def read_os_release(path: str = '/etc/os-release') -> dict[str, str]:
    data: dict[str, str] = {}
    try:
        with open(path, encoding='utf-8') as f:
            for line in f:
                if '=' in line:
                    k, _, v = line.strip().partition('=')
                    data[k] = v.strip('"').strip("'")
    except OSError:
        pass
    return data


def detect_os(*, os_release_path: str = '/etc/os-release') -> OsInfo:
    system = platform.system() or 'Unknown'
    info = OsInfo(system=system)
    if system == 'Linux':
        rel = read_os_release(os_release_path)
        info.distro_id = (rel.get('ID') or '').lower()
        info.distro_name = rel.get('NAME') or info.distro_id
        info.version = rel.get('VERSION_ID') or ''
        ids = {info.distro_id} | set((rel.get('ID_LIKE') or '').lower().split())
        for manager, family in MANAGER_IDS.items():
            if ids & family:
                info.manager = manager
                break
        if not info.manager:
            info.manager = 'apt' if shutil.which('apt') else 'dnf' if shutil.which('dnf') else ''
    elif system == 'Darwin':
        info.distro_name = 'macOS'
        info.manager = 'brew'
    return info


def install_command(manager: str, packages: list[str]) -> str:
    tmpl = MANAGER_INSTALL.get(manager, 'sudo apt install {}')
    joined = ' '.join(packages)
    return tmpl.format(joined)


class Doctor:
    def __init__(self, config: Config | None = None, *,
                 which=shutil.which, environ: dict | None = None,
                 os_release_path: str = '/etc/os-release') -> None:
        self.config = config
        self.which = which
        self.env = dict(environ if environ is not None else os.environ)
        self.os_info = detect_os(os_release_path=os_release_path)

    # ------------------------------------------------------------------ checks
    def fix_for(self, tools: list[str]) -> str | None:
        pm = self.os_info.manager
        pkgs: list[str] = []
        for tool in tools:
            pkg = TOOL_PACKAGES.get(tool, {}).get(pm)
            if pkg and pkg not in pkgs:
                pkgs.append(pkg)
        if not pkgs:
            return None
        return install_command(pm, pkgs)

    def check_python(self) -> Check:
        return Check('python', 'Python >= 3.10', OK,
                     f'found {platform.python_version()}')
        return Check('python', 'Python >= 3.10', MISS,
                     f'found {platform.python_version()}', 'Install Python 3.10+ from your distribution')

    def check_python_packages(self) -> list[Check]:
        checks = []

        def first_line(exc) -> str:
            text = str(exc).splitlines()
            return (text[0][:120] if text else exc.__class__.__name__)

        for mod in ('websockets', 'qrcode', 'pynput'):
            try:
                __import__(mod)
                checks.append(Check(f'py-{mod}', f'Python package: {mod}', OK))
            except Exception as exc:
                detail = first_line(exc)
                if mod == 'pynput' and self.os_info.system == 'Linux':
                    checks.append(Check(
                        f'py-{mod}', f'Python package: {mod}', WARN,
                        detail + ' — importable only inside a desktop session (uinput path does not need it)'))
                else:
                    checks.append(Check(f'py-{mod}', f'Python package: {mod}', MISS, detail,
                                        'python -m pip install moob --force-reinstall'))
        if self.os_info.system == 'Linux':
            for mod in ('evdev', 'Xlib'):
                try:
                    __import__(mod)
                    checks.append(Check(f'py-{mod}', f'Python package: {mod}', OK))
                except Exception as exc:
                    checks.append(Check(f'py-{mod}', f'Python package: {mod}', MISS, str(exc),
                                        'python -m pip install moob --force-reinstall'))
        try:
            import sounddevice  # noqa: F401

            checks.append(Check('py-sounddevice', 'Python package: sounddevice (optional)', OK,
                                'used for --mic-out / --speaker-in explicit routes'))
        except Exception:
            checks.append(Check('py-sounddevice', 'Python package: sounddevice (optional)', INFO,
                                'not installed',
                                'pip install "moob[audio]"   # only needed for explicit device routes'))
        return checks

    def check_session(self) -> Check:
        session = self.env.get('XDG_SESSION_TYPE', '')
        if session in ('wayland', 'x11'):
            return Check('session', 'Desktop session', OK, session)
        if self.env.get('DISPLAY') or self.env.get('WAYLAND_DISPLAY'):
            return Check('session', 'Desktop session', WARN,
                         'unknown session type but a display was detected')
        return Check('session', 'Desktop session', MISS, 'not a graphical session',
                     'Run moob from inside your desktop login session')

    def check_uinput(self) -> list[Check]:
        checks: list[Check] = []
        if self.os_info.system != 'Linux':
            checks.append(Check('uinput', 'uinput (Linux only)', INFO, 'not applicable here'))
            return checks
        if os.path.exists('/dev/uinput'):
            checks.append(Check('uinput-dev', '/dev/uinput device', OK, 'present'))
            if os.access('/dev/uinput', os.W_OK):
                checks.append(Check('uinput-access', 'uinput write access', OK,
                                    'current user may write'))
            else:
                user = self.env.get('USER') or '$USER'
                checks.append(Check('uinput-access', 'uinput write access', MISS,
                                    f'{user} cannot write /dev/uinput',
                                    f'sudo setfacl -m u:{user}:rw /dev/uinput\n'
                                    f'{UDEV_RULE}   # permanent rule\n'
                                    'sudo usermod -aG input $USER   # then re-login'))
        else:
            checks.append(Check('uinput-dev', '/dev/uinput device', MISS,
                               'kernel module not loaded',
                               'sudo modprobe uinput\n'
                               'sudo sh -c \'echo uinput > /etc/modules-load.d/uinput.conf\'   # load at boot\n'
                               f'{UDEV_RULE}\nsudo usermod -aG input $USER'))
        return checks

    def check_x11(self) -> Check:
        if self.env.get('XDG_SESSION_TYPE') == 'wayland' and not self.env.get('DISPLAY'):
            return Check('x11', 'X11 backend (fallback)', INFO,
                         'Wayland session: uinput is used instead')
        if self.env.get('DISPLAY'):
            return Check('x11', 'X11 backend', OK, f'DISPLAY={self.env["DISPLAY"]}')
        return Check('x11', 'X11 backend (fallback)', WARN,
                     'DISPLAY unset; on Linux uinput covers Wayland')

    def check_clipboard(self) -> Check:
        from .clipboard import available

        tool = available()
        if tool:
            return Check('clipboard', 'Unicode text tool', OK, tool)
        if self.os_info.system == 'Windows':
            return Check('clipboard', 'Unicode text tool', OK, 'PowerShell Set-Clipboard')
        return Check('clipboard', 'Unicode text tool', MISS, 'wl-copy/xclip/xsel not found',
                    self.fix_for(['wl-copy', 'xclip']))

    def check_pulse(self) -> list[Check]:
        checks: list[Check] = []
        if self.os_info.system != 'Linux':
            checks.append(Check('pulse', 'PipeWire/PulseAudio tools (Linux only)', INFO,
                                'use --mic-out/--speaker-in with moob[audio]'))
            return checks
        tools = ['pactl', 'paplay', 'parec']
        missing = [t for t in tools if not self.which(t)]
        if missing:
            checks.append(Check('pulse-tools', 'PipeWire/PulseAudio tools', MISS,
                                'missing: ' + ', '.join(missing), self.fix_for(missing)))
        else:
            checks.append(Check('pulse-tools', 'PipeWire/PulseAudio tools', OK,
                                'pactl, paplay, parec available'))
            try:
                import subprocess as sp

                out = sp.check_output(['pactl', 'info'], stderr=sp.DEVNULL, timeout=5).decode()
                server = next((ln.split(':', 1)[1].strip() for ln in out.splitlines()
                               if ln.startswith('Server Name')), 'audio server')
                checks.append(Check('pulse-server', 'Audio server reachable', OK, server))
            except Exception as exc:
                checks.append(Check('pulse-server', 'Audio server reachable', MISS,
                                    f'pactl info failed: {exc}',
                                    'Make sure PipeWire/PulseAudio is running in your desktop session'))
        return checks

    def check_backend(self) -> tuple[Check, object | None]:
        from .inputs import create_backend, supported_codes

        choice = create_backend()
        if choice.backend is None:
            lines = choice.messages
            text = '; '.join(m.text for m in lines if m.level == 'error') or 'no input backend available'
            fix = next((m.fix for m in lines if m.fix), None)
            return Check('backend', 'Input backend', MISS, text, fix), choice
        count = len(supported_codes(choice.backend))
        return Check('backend', 'Input backend', OK,
                     f'{choice.name} ({count} keys ready)'), choice

    def run(self) -> list[Check]:
        checks: list[Check] = [
            self.check_python(),
            *self.check_python_packages(),
            self.check_session(),
            *self.check_uinput(),
            self.check_x11(),
            self.check_clipboard(),
            *self.check_pulse(),
        ]
        backend_check, choice = self.check_backend()
        checks.append(backend_check)
        checks.append(Check('version', 'moob version', OK, __version__))
        return checks

    # ------------------------------------------------------------------ report
    def report(self, checks: list[Check] | None = None) -> str:
        checks = checks if checks is not None else self.run()
        icon = {OK: '[ OK ]', WARN: '[WARN]', MISS: '[FAIL]', INFO: '[INFO]'}
        out: list[str] = []
        out.append(f'moob {__version__} doctor — {self.os_info.label or self.os_info.system}'
                   f' · package manager: {self.os_info.manager or "unknown"}')
        out.append('')
        for c in checks:
            line = f'{icon[c.status]} {c.title}'
            if c.detail:
                line += f' — {c.detail}'
            out.append(line)
            if c.fix:
                for fx in c.fix.splitlines():
                    out.append(f'         → {fx}')
        missing_pkgs: list[str] = []
        for c in checks:
            if c.status == MISS and c.fix and c.id != 'backend':
                missing_pkgs.append(c.fix)
        out.append('')
        if self.os_info.system == 'Linux' and self.os_info.manager:
            pkgs: list[str] = []
            for tool in ('wl-copy', 'xclip', 'pactl'):
                pkg = TOOL_PACKAGES.get(tool, {}).get(self.os_info.manager)
                if pkg and pkg not in pkgs:
                    pkgs.append(pkg)
            if pkgs:
                out.append('One command to install everything missing (most systems):')
                out.append('  ' + install_command(self.os_info.manager, pkgs))
                out.append('')
        if any(not c.ok() for c in checks):
            out.append('Fix the [FAIL] items above, then run: moob doctor')
        else:
            out.append('All good. Start with: moob serve --host 0.0.0.0 --virtual-mic --system-audio')
        return '\n'.join(out)

    def to_json(self, checks: list[Check] | None = None) -> str:
        checks = checks if checks is not None else self.run()
        payload = {
            'version': __version__,
            'os': self.os_info.label,
            'package_manager': self.os_info.manager,
            'ok': all(c.ok() for c in checks),
            'checks': [
                {'id': c.id, 'title': c.title, 'status': c.status,
                 'detail': c.detail, 'fix': c.fix}
                for c in checks
            ],
        }
        return json.dumps(payload, ensure_ascii=False, indent=2)


@dataclass
class StartupReport:
    lines: list[str] = field(default_factory=list)
    critical: bool = False


def startup_check(config: Config, choice=None) -> StartupReport:
    """Compact check printed before the server starts. critical=True = abort."""
    doc = Doctor(config)
    lines: list[str] = []
    critical = False

    def add(level: str, text: str, fix: str | None = None) -> None:
        nonlocal critical
        prefix = {'error': '[FAIL]', 'warn': '[WARN]', 'info': '[INFO]'}.get(level, '[ OK ]')
        lines.append(f'{prefix} {text}')
        if fix:
            lines.extend(f'       → {fx}' for fx in fix.splitlines())
        if level == 'error':
            critical = True

    from .inputs import create_backend

    if choice is None:
        choice = create_backend(force_uinput=config.uinput, force_x11=config.x11)
    if choice.backend is None:
        for m in choice.messages:
            add(m.level, m.text, m.fix)
        add('error', 'No input backend is available on this system — see "moob doctor"')
        return StartupReport(lines, critical=True)

    session = doc.env.get('XDG_SESSION_TYPE', '')
    lines.append(f'[ OK ] Input backend: {choice.name} (session: {session or "unknown"})')
    for m in choice.messages:
        add(m.level, m.text, m.fix)

    from .clipboard import available

    tool = available()
    if tool:
        lines.append(f'[ OK ] Unicode text: {tool}')
    else:
        add('warn', 'Unicode paste disabled (no wl-copy/xclip/xsel) — '
                    'physical-key typing still works', doc.fix_for(['wl-copy', 'xclip']))

    if config.mic_ready or config.speaker_ready:
        if doc.os_info.system == 'Linux':
            missing = [t for t in ('pactl', 'paplay', 'parec') if not doc.which(t)]
            if missing:
                add('warn', f'Audio features disabled: missing tools {", ".join(missing)} '
                            '— keyboard/mouse still work', doc.fix_for(missing))
            else:
                lines.append('[ OK ] Audio: PipeWire/PulseAudio tools found'
                             + (' — microphone route: virtual sink' if config.virtual_mic else '')
                             + (' — system audio: default monitor' if config.system_audio else ''))
    if not config.mic_ready:
        lines.append('[INFO] Phone microphone needs --virtual-mic (Linux) or --mic-out')
    if not config.speaker_ready:
        lines.append('[INFO] System audio needs --system-audio (Linux) or --speaker-in')

    if config.host in ('127.0.0.1', 'localhost', '::1'):
        lines.append('[INFO] Listening on localhost only — add --host 0.0.0.0 to let your phone connect')
    return StartupReport(lines, critical)
