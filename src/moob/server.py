"""WebSocket server: authentication, event dispatch, HTTP UI, audio sessions."""
from __future__ import annotations

import asyncio
import hmac
import json
import os
import platform
import ssl
from http import HTTPStatus
from pathlib import Path

from websockets.asyncio.server import serve
from websockets.datastructures import Headers
from websockets.http11 import Response

from .audio import AudioRouter
from .clipboard import copy_unicode
from .config import Config
from .inputs import InputBackend

UI_PATHS = ('/', '/moob.html', '/keyboard-remote.html', '/peripheral-remote.html', '/peripheral-remote-v3.html')

OS_NAME = platform.system()


def load_ui_bytes(config: Config) -> bytes:
    """Embedded UI HTML, or the file given with --html."""
    if config.html:
        try:
            return Path(config.html).read_bytes()
        except OSError as exc:
            raise SystemExit(f'--html file not readable: {exc}') from exc
    from importlib.resources import files

    return (files('moob').joinpath('data/moob.html')).read_bytes()


class Session:
    """State for one authenticated controller connection."""

    def __init__(self, server: RemoteServer, ws) -> None:
        self.server = server
        self.ws = ws
        self.backend: InputBackend = server.backend
        self.audio: AudioRouter = server.audio
        self.config = server.config
        self.keys: dict[str, object] = {}
        self.buttons: dict[str, object] = {}
        self.mic = None
        self.speaker = None
        self.speaker_task: asyncio.Task | None = None

    async def send(self, **msg) -> None:
        await self.ws.send(json.dumps(msg))

    async def error(self, exc, area: str | None = None) -> None:
        await self.send(type='error', message=str(exc), area=area)

    # ---- input release -----------------------------------------------------
    def release(self) -> None:
        for k in reversed(list(self.keys.values())):
            try:
                self.backend.release(k)
            except Exception:
                pass
        for b in self.buttons.values():
            try:
                self.backend.release_button(b)
            except Exception:
                pass
        self.keys.clear()
        self.buttons.clear()

    # ---- audio -------------------------------------------------------------
    async def stop_mic(self) -> None:
        if self.mic:
            stream, self.mic = self.mic, None
            await stream.stop()

    async def stop_speaker(self) -> None:
        if self.speaker_task:
            self.speaker_task.cancel()
            try:
                await self.speaker_task
            except (asyncio.CancelledError, Exception):
                pass
            self.speaker_task = None
        if self.speaker:
            stream, self.speaker = self.speaker, None
            await stream.stop()

    def _mic_error_cb(self, message: str) -> None:
        asyncio.get_running_loop().create_task(self.error(message, 'mic'))

    def _speaker_error_cb(self, message: str) -> None:
        asyncio.get_running_loop().create_task(self.error(message, 'speaker'))

    async def _pump_speaker(self, stream) -> None:
        try:
            async for frame in stream.frames():
                await self.ws.send(frame)
        except (ConnectionError, asyncio.CancelledError):
            pass

    # ---- binary mic frames --------------------------------------------------
    def binary(self, msg: bytes) -> None:
        if (self.mic is None or msg[:1] != b'\x01' or len(msg) < 3
                or len(msg) % 2 != 1 or len(msg) > 65537):
            return
        try:
            self.mic.feed(msg[1:])
        except Exception:
            pass

    # ---- events --------------------------------------------------------------
    async def event(self, m: dict) -> None:
        t = m.get('type')
        if t == 'ping':
            await self.send(type='pong', t=m.get('t'))
            return
        if t == 'release_all':
            self.release()
            return
        if t == 'key':
            c = str(m['code'])
            if m.get('down') is True:
                if c not in self.keys:
                    k = self.backend.key(c)
                    self.backend.press(k)
                    self.keys[c] = k
                elif m.get('repeat') is True:
                    self.backend.press(self.keys[c], repeat=True)
            elif c in self.keys:
                k = self.keys.pop(c)
                self.backend.release(k)
            return
        if t == 'mouse_button':
            c = m['button']
            if c not in ('left', 'middle', 'right'):
                raise ValueError('Unsupported mouse button')
            if m.get('down') is True:
                if c not in self.buttons:
                    b = self.backend.button(c)
                    self.backend.press_button(b)
                    self.buttons[c] = b
            elif c in self.buttons:
                self.backend.release_button(self.buttons.pop(c))
            return
        if t == 'mouse_move':
            self.backend.move(int(m['dx']), int(m['dy']))
            return
        if t == 'mouse_scroll':
            self.backend.scroll(int(m['dx']), int(m['dy']))
            return
        if t == 'text':
            s = m['text']
            if not isinstance(s, str):
                raise ValueError('Text must be a string')
            self.release()
            mode = m.get('mode', 'paste')
            if mode == 'keys':
                await asyncio.to_thread(self.backend.type_text, s)
            else:
                # Clipboard paste is explicit; no clipboard reads are performed.
                await asyncio.to_thread(copy_unicode, s)
                await asyncio.sleep(0.045)
                combo = ['MetaLeft' if OS_NAME == 'Darwin' else 'ControlLeft']
                if mode == 'terminal' and OS_NAME != 'Darwin':
                    combo.append('ShiftLeft')
                combo.append('KeyV')
                keys = []
                try:
                    for code in combo:
                        k = self.backend.key(code)
                        self.backend.press(k)
                        keys.append(k)
                finally:
                    for k in reversed(keys):
                        try:
                            self.backend.release(k)
                        except Exception:
                            pass
            await self.send(type='text_status', ok=True, message='Text delivered using ' + mode)
            return
        if t == 'mic_start':
            try:
                await self.stop_mic()
                self.mic = await self.audio.start_mic(int(m['rate']), self._mic_error_cb)
                await self.send(type='audio_status', area='mic', message=self.mic_status_text())
            except Exception as e:
                await self.stop_mic()
                await self.error(e, 'mic')
            return
        if t == 'mic_stop':
            await self.stop_mic()
            return
        if t == 'speaker_start':
            try:
                await self.stop_speaker()
                self.speaker = await self.audio.start_speaker(self._speaker_error_cb)
                await self.send(type='speaker_format', rate=self.speaker.rate,
                                channels=self.speaker.channels)
                await self.send(type='audio_status', area='speaker', message='Receiving audio')
                self.speaker_task = asyncio.create_task(self._pump_speaker(self.speaker))
            except Exception as e:
                await self.stop_speaker()
                await self.error(e, 'speaker')
            return
        if t == 'speaker_stop':
            await self.stop_speaker()
            return
        raise ValueError('Unknown event type')

    def mic_status_text(self) -> str:
        if self.config.virtual_mic:
            return 'Peripheral Remote Microphone active'
        return 'Receiver mic output active'


class RemoteServer:
    """Owns global state shared across connections."""

    def __init__(self, config: Config, backend: InputBackend, audio: AudioRouter, *,
                 printer=print) -> None:
        self.config = config
        self.backend = backend
        self.audio = audio
        self.printer = printer
        self.ui = load_ui_bytes(config)
        self.active = None
        self.active_id: str | None = None
        self.active_done: asyncio.Event | None = None

    # ---- HTTP (same port as WebSocket) --------------------------------------
    def http_request(self, connection, request):
        if request.headers.get('Upgrade', '').lower() == 'websocket':
            return None
        if request.path.split('?', 1)[0] not in UI_PATHS:
            return connection.respond(HTTPStatus.NOT_FOUND, 'Not found')
        body = self.ui
        return Response(200, 'OK', Headers([
            ('Content-Type', 'text/html; charset=utf-8'),
            ('Content-Length', str(len(body))),
            ('Cache-Control', 'no-store'),
            ('X-Content-Type-Options', 'nosniff'),
            ('Referrer-Policy', 'no-referrer'),
        ]), body)

    # ---- WebSocket ----------------------------------------------------------
    async def handler(self, ws) -> None:
        session: Session | None = None
        token = self.config.resolved_token
        try:
            msg = await asyncio.wait_for(ws.recv(), 10)
            m = json.loads(msg) if isinstance(msg, str) else {}
            supplied = m.get('token')
            if (m.get('type') != 'auth' or m.get('version') != 1
                    or not isinstance(supplied, str)
                    or not hmac.compare_digest(supplied.encode(), token.encode())):
                await ws.send(json.dumps({'type': 'error',
                                          'message': 'Invalid pairing token or version'}))
                await ws.close(code=1008)
                return
            client_id = m.get('client_id')
            if (not isinstance(client_id, str) or len(client_id) != 32
                    or any(c not in '0123456789abcdef' for c in client_id)):
                client_id = None
            if self.active is not None:
                if client_id and client_id == self.active_id:
                    previous, done = self.active, self.active_done
                    await previous.close(code=1012, reason='Controller reconnect')
                    try:
                        await asyncio.wait_for(done.wait(), 5)
                    except asyncio.TimeoutError:
                        pass
                if self.active is not None:
                    await ws.send(json.dumps(
                        {'type': 'error', 'message': 'Another controller is connected'}))
                    await ws.close(code=1008)
                    return
            self.active = ws
            self.active_id = client_id
            self.active_done = asyncio.Event()
            session = Session(self, ws)
            self.printer('Paired controller:', ws.remote_address)
            await session.send(type='hello', ok=True, os=OS_NAME, version=1,
                               backend=self.backend.name,
                               mic=self.audio.mic_enabled,
                               speaker=self.audio.speaker_enabled)
            while True:
                msg = await ws.recv()
                try:
                    if isinstance(msg, bytes):
                        session.binary(msg)
                    else:
                        m = json.loads(msg)
                        if not isinstance(m, dict):
                            raise ValueError('Expected JSON object')
                        await session.event(m)
                except Exception as e:
                    await session.error(e)
        except asyncio.CancelledError:
            raise
        except Exception:
            if session:
                self.printer('Controller disconnected')
        finally:
            if session:
                session.release()
                await session.stop_mic()
                await session.stop_speaker()
                if self.active is ws:
                    self.active = None
                    self.active_id = None
                    if self.active_done:
                        self.active_done.set()
                    self.active_done = None
            try:
                await ws.close()
            except Exception:
                pass

    async def run(self) -> None:
        tls = None
        if self.config.cert:
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.load_cert_chain(self.config.cert, self.config.key)
        async with serve(self.handler, self.config.host, self.config.port,
                         ssl=tls, process_request=self.http_request,
                         ping_interval=20, ping_timeout=60, max_size=None):
            await asyncio.Future()


def open_firewall_hint(config: Config, printer=print) -> None:
    if os.name == 'posix' and config.host in ('0.0.0.0', '::'):
        printer('[INFO] If your phone cannot connect, open the port in the firewall:')
        printer('       sudo firewall-cmd --add-port=' + str(config.port) + '/tcp   # Fedora, temporary')
        printer('       sudo firewall-cmd --permanent --add-port=' + str(config.port) + '/tcp')
        printer('       # Debian/Ubuntu: sudo ufw allow ' + str(config.port) + '/tcp')
