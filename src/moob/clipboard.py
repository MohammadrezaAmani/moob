"""Unicode text delivery through the destination clipboard.

Supports Wayland (wl-clipboard), X11 (xclip/xsel), macOS (pbcopy) and Windows
(PowerShell Set-Clipboard via UTF-8 base64 so every Unicode character survives).
"""
from __future__ import annotations

import os
import platform
import shutil
import subprocess


class ClipboardError(RuntimeError):
    """Raised when no clipboard tool is available; carries the fix command."""


def _linux_fix() -> str:
    session = os.environ.get('XDG_SESSION_TYPE', '')
    if os.environ.get('WAYLAND_DISPLAY') or session == 'wayland':
        return 'sudo dnf install wl-clipboard   # Debian/Ubuntu: sudo apt install wl-clipboard'
    return 'sudo dnf install xclip xsel   # Debian/Ubuntu: sudo apt install xclip xsel'


def copy_unicode(text: str) -> None:
    """Place *text* on the system clipboard. Raises ClipboardError with a fix."""
    os_name = platform.system()
    if os_name == 'Linux':
        if os.environ.get('WAYLAND_DISPLAY') and shutil.which('wl-copy'):
            cmd = ['wl-copy', '--type', 'text/plain;charset=utf-8']
        elif shutil.which('xclip'):
            cmd = ['xclip', '-selection', 'clipboard', '-in']
        elif shutil.which('xsel'):
            cmd = ['xsel', '--clipboard', '--input']
        else:
            raise ClipboardError('Install wl-clipboard (Wayland) or xclip (X11) for Unicode text. ' + _linux_fix())
    elif os_name == 'Darwin':
        if not shutil.which('pbcopy'):
            raise ClipboardError('pbcopy is missing; install macOS developer tools')
        cmd = ['pbcopy']
    elif os_name == 'Windows':
        import base64

        data = base64.b64encode(text.encode('utf-8')).decode('ascii')
        cmd = ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command',
               '$s=[Console]::In.ReadToEnd(); '
               'Set-Clipboard -Value ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($s)))']
        text = data
    else:
        raise ClipboardError(f'Clipboard text is not supported on {os_name}')

    subprocess.run(cmd, input=text.encode('utf-8'),
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)


def available() -> str | None:
    """Name of the clipboard tool that would be used right now, or None."""
    os_name = platform.system()
    if os_name == 'Linux':
        if os.environ.get('WAYLAND_DISPLAY') and shutil.which('wl-copy'):
            return 'wl-copy'
        if shutil.which('xclip'):
            return 'xclip'
        if shutil.which('xsel'):
            return 'xsel'
        return None
    if os_name == 'Darwin':
        return 'pbcopy' if shutil.which('pbcopy') else None
    if os_name == 'Windows':
        return 'powershell'
    return None
