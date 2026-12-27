"""Command line interface: ``moob serve|doctor|list-audio``.

For backward compatibility flags work without the ``serve`` subcommand, e.g.
``moob --host 0.0.0.0 --virtual-mic`` runs the receiver.
"""
from __future__ import annotations

import argparse
import asyncio
import os
import platform
import signal

from . import __version__
from .audio import AudioError, AudioRouter, PulseState, list_audio
from .config import Config
from .inputs import create_backend


def _add_serve_flags(p: argparse.ArgumentParser) -> None:
    p.add_argument('--host', default='127.0.0.1', help='Bind address (use 0.0.0.0 for the LAN)')
    p.add_argument('--advertise-host', help='LAN hostname/IP used by the pairing QR')
    p.add_argument('--qr-file', help='Optional path for a private PNG pairing QR')
    p.add_argument('--no-qr', action='store_true', help='Do not print the terminal QR code')
    p.add_argument('--port', type=int, default=8765)
    p.add_argument('--token', default=None, help='Fixed pairing code (default: fresh random code)')
    p.add_argument('--cert', help='TLS certificate (enables wss/https)')
    p.add_argument('--key', help='TLS private key')
    p.add_argument('--html', help='Serve a custom UI file instead of the bundled one')
    p.add_argument('--list-audio', action='store_true', help='List audio devices and exit')
    p.add_argument('--uinput', action='store_true',
                   help='Force the Linux virtual input device (Wayland; needs /dev/uinput access)')
    p.add_argument('--x11', action='store_true',
                   help='Force the X11 backend (XWayland may not reach native Wayland apps)')
    p.add_argument('--virtual-mic', action='store_true',
                   help='Create a temporary PipeWire/PulseAudio virtual microphone (Linux)')
    p.add_argument('--system-audio', action='store_true',
                   help='Stream the default Linux output monitor to the phone')
    p.add_argument('--mic-out', help='Explicit output device for incoming remote mic audio')
    p.add_argument('--speaker-in', help='Explicit input/monitor device for outgoing system audio')
    p.add_argument('--speaker-rate', type=int, default=48000)
    p.add_argument('--speaker-channels', type=int, choices=(1, 2), default=2)


def build_parser() -> argparse.ArgumentParser:
    doc = ('Use your phone as a wireless keyboard, touchpad, media remote and microphone '
           'for this computer. Run only on a computer you own or administer.')
    parser = argparse.ArgumentParser(prog='moob', description=doc)
    parser.add_argument('--version', action='version',
                        version=f'moob {__version__}')
    sub = parser.add_subparsers(dest='command')
    serve_p = sub.add_parser('serve', help='Run the receiver (default)')
    _add_serve_flags(serve_p)
    doctor_p = sub.add_parser('doctor', help='Check this system and print missing requirements')
    doctor_p.add_argument('--json', action='store_true', help='Machine-readable output')
    sub.add_parser('list-audio', help='List audio devices (pactl or PortAudio)')
    sub.add_parser('version', help='Print version')
    return parser


def _parse(argv: list[str]) -> argparse.Namespace:
    parser = build_parser()
    known = {'serve', 'doctor', 'list-audio', 'version', '-h', '--help', '--version'}
    if argv and argv[0] not in known:
        argv = ['serve', *argv]
    elif not argv:
        argv = ['serve']
    return parser.parse_args(argv)


def _validate(args: argparse.Namespace, parser: argparse.ArgumentParser) -> None:
    os_name = platform.system()
    if args.uinput and args.x11:
        parser.error('Choose either --uinput or --x11')
    if args.virtual_mic and args.mic_out is not None:
        parser.error('Choose --virtual-mic or --mic-out')
    if args.system_audio and args.speaker_in is not None:
        parser.error('Choose --system-audio or --speaker-in')
    if (args.virtual_mic or args.system_audio) and os_name != 'Linux':
        parser.error('Virtual microphone/system monitor auto routing is Linux only')
    if bool(args.cert) != bool(args.key):
        parser.error('Provide both --cert and --key')
    if args.token is not None and not args.token:
        parser.error('Empty token is not allowed')
    if os_name == 'Linux' and not args.x11 and not args.uinput and (
            os.environ.get('XDG_SESSION_TYPE') == 'wayland'
            or os.environ.get('WAYLAND_DISPLAY')):
        args.uinput = True  # Wayland needs uinput to reach native apps


def _cmd_serve(args: argparse.Namespace, parser: argparse.ArgumentParser) -> int:
    _validate(args, parser)
    config = Config.from_args(args)

    if args.list_audio:
        try:
            print(list_audio(config))
        except AudioError as exc:
            print(exc)
            return 1
        return 0

    from .doctor import startup_check

    choice = create_backend(force_uinput=config.uinput, force_x11=config.x11)
    report = startup_check(config, choice)
    for line in report.lines:
        print(line, flush=True)
    if report.critical or choice.backend is None:
        print('Run "moob doctor" for a full system check.', flush=True)
        return 2
    audio = AudioRouter(config, state=PulseState(),
                        on_mic_sink_ready=lambda sink: print(
                            'Virtual microphone: Peripheral_Remote_Microphone '
                            '(select it as your microphone)', flush=True))

    from .pairing import print_pairing
    from .server import RemoteServer, open_firewall_hint

    server = RemoteServer(config, choice.backend, audio)
    tls = bool(config.cert)
    print(f'Listening on {"wss" if tls else "ws"}://{config.host}:{config.port}', flush=True)
    print('Pairing token:', config.resolved_token, flush=True)
    print('Input backend:', choice.name, flush=True)
    print_pairing(config, tls)
    open_firewall_hint(config)
    if not tls and config.host not in ('127.0.0.1', 'localhost', '::1'):
        print('WARNING: unencrypted LAN connection. '
              'Use only a trusted private network or configure TLS.', flush=True)

    def _stop(*_a):
        raise KeyboardInterrupt

    try:
        if os.name == 'posix':
            for sig in (signal.SIGTERM, signal.SIGHUP):
                try:
                    signal.signal(sig, _stop)
                except (ValueError, OSError):
                    pass
        asyncio.run(server.run())
    except KeyboardInterrupt:
        pass
    finally:
        audio.cleanup()
    return 0


def _cmd_doctor(args: argparse.Namespace) -> int:
    from .doctor import Doctor

    doc = Doctor()
    if args.json:
        print(doc.to_json())
        return 0
    checks = doc.run()
    print(doc.report(checks))
    return 0 if all(c.ok() for c in checks) else 1


def main(argv: list[str] | None = None) -> int:
    import sys

    argv = list(sys.argv[1:] if argv is None else argv)
    args = _parse(argv)
    if args.command == 'doctor':
        return _cmd_doctor(args)
    if args.command == 'list-audio':
        try:
            print(list_audio(Config()))
        except AudioError as exc:
            print(exc)
            return 1
        return 0
    if args.command == 'version':
        print(f'moob {__version__}')
        return 0
    return _cmd_serve(args, build_parser())


if __name__ == '__main__':
    raise SystemExit(main())
