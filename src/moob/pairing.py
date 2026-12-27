"""Pairing: LAN address discovery, pairing URL and terminal QR code.

The QR encodes ``http(s)://HOST:PORT/#endpoint=ws(s)://HOST:PORT&token=…``
which the bundled web UI auto-imports from the URL fragment.
"""
from __future__ import annotations

import os
import socket
from urllib.parse import urlencode, urlsplit, urlunsplit

from .config import Config


def advertised_host(config: Config) -> str:
    if config.advertise_host:
        return config.advertise_host
    if config.host not in ('0.0.0.0', '::'):
        return config.host
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.connect(('192.0.2.1', 9))  # TEST-NET; no packet is actually sent
            return sock.getsockname()[0]
    except OSError:
        return socket.gethostname()


def pairing_url(config: Config, tls: bool) -> str:
    host = advertised_host(config)
    if ':' in host and not host.startswith('['):
        host = '[' + host + ']'
    default = 443 if tls else 80
    netloc = host if config.port == default else f'{host}:{config.port}'
    server = ('wss' if tls else 'ws') + '://' + netloc
    origin = urlunsplit(('https' if tls else 'http', netloc, '/', '', ''))
    u = urlsplit(origin)
    if u.scheme not in ('http', 'https') or not u.netloc:
        raise ValueError('Invalid QR frontend URL')
    fragment = urlencode({'endpoint': server, 'token': config.resolved_token})
    return urlunsplit((u.scheme, u.netloc, u.path or '/', u.query, fragment))


def print_pairing(config: Config, tls: bool, *, printer=print) -> str:
    url = pairing_url(config, tls)
    printer('Pairing link (private): ' + url)
    if config.no_qr:
        return url
    try:
        import qrcode

        qr = qrcode.QRCode(error_correction=qrcode.constants.ERROR_CORRECT_M, border=4)
        qr.add_data(url)
        qr.make(fit=True)
        qr.print_ascii(invert=True)
        if config.qr_file:
            try:
                fd = os.open(config.qr_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
                with os.fdopen(fd, 'wb') as f:
                    qr.make_image().save(f, format='PNG')
                printer('Private QR image saved: ' + config.qr_file)
            except FileExistsError:
                printer(f'Not overwriting existing QR file: {config.qr_file}')
            except ImportError:
                printer('QR image needs Pillow: pip install "moob[png]" — link above still works')
    except ImportError:
        printer('Install qrcode to display the QR; pairing link works now.')
    except Exception as exc:  # pragma: no cover
        printer(f'QR generation: {exc}')
    return url
