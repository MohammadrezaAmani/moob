"""Shared fakes: input backend, audio router and a real-server harness."""
from __future__ import annotations

import asyncio

import pytest
from websockets.asyncio.server import serve

from moob.config import Config
from moob.server import RemoteServer


class FakeBackend:
    name = 'fake'

    def __init__(self) -> None:
        self.keys_pressed: list = []
        self.keys_released: list = []
        self.repeats: list = []
        self.buttons_pressed: list = []
        self.buttons_released: list = []
        self.moves: list = []
        self.scrolls: list = []
        self.typed: list = []

    def key(self, code: str):
        return ('key', code)

    def press(self, token, repeat: bool = False) -> None:
        (self.repeats if repeat else self.keys_pressed).append(token)

    def release(self, token) -> None:
        self.keys_released.append(token)

    def button(self, name: str):
        return ('btn', name)

    def press_button(self, token) -> None:
        self.buttons_pressed.append(token)

    def release_button(self, token) -> None:
        self.buttons_released.append(token)

    def move(self, dx: int, dy: int) -> None:
        self.moves.append((dx, dy))

    def scroll(self, dx: int, dy: int) -> None:
        self.scrolls.append((dx, dy))

    def type_text(self, text: str) -> None:
        self.typed.append(text)


class FakeMicStream:
    def __init__(self) -> None:
        self.fed: list[bytes] = []
        self.stopped = False

    def feed(self, pcm: bytes) -> None:
        self.fed.append(pcm)

    async def stop(self) -> None:
        self.stopped = True


class FakeSpeakerStream:
    rate = 48000
    channels = 2

    def __init__(self) -> None:
        self.stopped = False

    async def _frames(self):
        for chunk in (b'\x02' + b'\x01\x00' * 40, b'\x02' + b'\x02\x00' * 40):
            yield chunk

    def frames(self):
        return self._frames()

    async def stop(self) -> None:
        self.stopped = True


class FakeAudio:
    def __init__(self, mic_enabled=True, speaker_enabled=True, mic_error=None,
                 speaker_error=None) -> None:
        self._mic_enabled = mic_enabled
        self._speaker_enabled = speaker_enabled
        self.mic_error = mic_error
        self.speaker_error = speaker_error
        self.mic_rate: int | None = None
        self.mic_stream: FakeMicStream | None = None
        self.mic_errors: list[str] = []
        self.speaker_errors: list[str] = []

    @property
    def mic_enabled(self) -> bool:
        return self._mic_enabled

    @property
    def speaker_enabled(self) -> bool:
        return self._speaker_enabled

    async def start_mic(self, rate: int, on_error):
        if self.mic_error:
            raise RuntimeError(self.mic_error)
        self.mic_rate = rate
        self.mic_stream = FakeMicStream()
        return self.mic_stream

    async def start_speaker(self, on_error):
        if self.speaker_error:
            raise RuntimeError(self.speaker_error)
        return FakeSpeakerStream()


class AppHarness:
    """Runs a real RemoteServer on a random localhost port."""

    def __init__(self, *, token='testtoken123', backend=None, audio=None, config=None) -> None:
        self.backend = backend or FakeBackend()
        self.audio = audio or FakeAudio()
        self.config = config or Config(host='127.0.0.1', port=0, resolved_token=token)
        self.server = RemoteServer(self.config, self.backend, self.audio, printer=lambda *a: None)
        self.port: int | None = None
        self._srv = None

    async def __aenter__(self) -> AppHarness:
        self._srv = await serve(self.server.handler, '127.0.0.1', 0,
                                 process_request=self.server.http_request,
                                 ping_interval=None, max_size=None)
        self.port = self._srv.sockets[0].getsockname()[1]
        return self

    async def __aexit__(self, *exc) -> None:
        self._srv.close()
        await self._srv.wait_closed()

    def url(self) -> str:
        return f'ws://127.0.0.1:{self.port}'

    async def connect(self, token='testtoken123', client_id='a' * 32):
        import websockets

        ws = await websockets.connect(self.url())
        await ws.send(__import__('json').dumps(
            {'type': 'auth', 'token': token, 'version': 1, 'client_id': client_id}))
        return ws

    async def send(self, ws, **msg):
        import json

        await ws.send(json.dumps(msg))

    async def recv_json(self, ws):
        import json

        return json.loads(await ws.recv())

    async def recv_until(self, ws, type_: str, tries: int = 20):
        import json

        for _ in range(tries):
            data = await ws.recv()
            if isinstance(data, bytes):  # skip audio frames while looking for JSON
                continue
            m = json.loads(data)
            if m.get('type') == type_:
                return m
        raise AssertionError(f'no {type_} message')


def run(coro):
    return asyncio.run(coro)


@pytest.fixture
def fake_backend():
    return FakeBackend()
