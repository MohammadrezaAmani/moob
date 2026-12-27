"""Integration tests against a real WebSocket server + HTTP on the same port."""
from __future__ import annotations

import json

import websockets

from conftest import AppHarness, FakeAudio, FakeBackend, run


def test_wrong_token_is_rejected():
    async def scenario():
        async with AppHarness() as app:
            ws = await websockets.connect(app.url())
            await ws.send(json.dumps({'type': 'auth', 'token': 'WRONG', 'version': 1,
                                      'client_id': 'a' * 32}))
            msg = json.loads(await ws.recv())
            assert msg['type'] == 'error'
            assert 'token' in msg['message']
            closed = await ws.wait_closed()
            assert ws.close_code == 1008
            assert closed is None or closed

    run(scenario())


def test_bad_version_is_rejected():
    async def scenario():
        import asyncio

        async with AppHarness() as app:
            ws = await websockets.connect(app.url())
            await ws.send(json.dumps({'type': 'auth', 'token': 'testtoken123', 'version': 2,
                                      'client_id': 'a' * 32}))
            msg = json.loads(await ws.recv())
            assert msg['type'] == 'error'
            await asyncio.wait_for(ws.wait_closed(), 5)
            assert ws.close_code == 1008

    run(scenario())


def test_hello_and_ping_pong():
    async def scenario():
        async with AppHarness() as app:
            ws = await app.connect()
            hello = await app.recv_json(ws)
            assert hello['type'] == 'hello' and hello['ok'] is True
            assert hello['version'] == 1
            assert hello['backend'] == 'fake'
            assert hello['mic'] is True and hello['speaker'] is True
            await app.send(ws, type='ping', t=12345)
            pong = await app.recv_json(ws)
            assert pong['type'] == 'pong' and pong['t'] == 12345
            await ws.close()

    run(scenario())


def test_key_press_release_and_repeat():
    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)  # hello
            await app.send(ws, type='key', code='KeyA', down=True)
            await app.send(ws, type='key', code='KeyA', down=True, repeat=True)
            await app.send(ws, type='key', code='KeyA', down=False)
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert backend.keys_pressed == [('key', 'KeyA')]
            assert backend.repeats == [('key', 'KeyA')]
            assert backend.keys_released == [('key', 'KeyA')]
            await ws.close()

    run(scenario())


def test_mouse_events():
    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='mouse_move', dx=5, dy=-7)
            await app.send(ws, type='mouse_scroll', dx=0, dy=2)
            await app.send(ws, type='mouse_button', button='right', down=True)
            await app.send(ws, type='mouse_button', button='right', down=False)
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert backend.moves == [(5, -7)]
            assert backend.scrolls == [(0, 2)]
            assert backend.buttons_pressed == [('btn', 'right')]
            assert backend.buttons_released == [('btn', 'right')]
            await ws.close()

    run(scenario())


def test_release_all_frees_held_inputs():
    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='key', code='ShiftLeft', down=True)
            await app.send(ws, type='mouse_button', button='left', down=True)
            await app.send(ws, type='release_all')
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert backend.keys_released == [('key', 'ShiftLeft')]
            assert backend.buttons_released == [('btn', 'left')]
            await ws.close()

    run(scenario())


def test_text_paste_uses_clipboard_and_ctrl_v(monkeypatch):
    import moob.server as server_mod

    pasted = []

    def fake_copy(text):
        pasted.append(text)

    monkeypatch.setattr(server_mod, 'copy_unicode', fake_copy)

    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='text', text='سلام', mode='paste')
            status = await app.recv_until(ws, 'text_status')
            assert status['ok'] is True and 'paste' in status['message']
            assert pasted == ['سلام']
            assert [('key', 'ControlLeft'), ('key', 'KeyV')] == backend.keys_pressed
            assert [('key', 'KeyV'), ('key', 'ControlLeft')] == backend.keys_released
            await ws.close()

    run(scenario())


def test_text_terminal_adds_shift_on_linux(monkeypatch):
    import moob.server as server_mod

    monkeypatch.setattr(server_mod, 'copy_unicode', lambda text: None)

    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='text', text='$ ls', mode='terminal')
            await app.recv_until(ws, 'text_status')
            if server_mod.OS_NAME != 'Darwin':
                assert [('key', 'ControlLeft'), ('key', 'ShiftLeft'), ('key', 'KeyV')] \
                    == backend.keys_pressed
            await ws.close()

    run(scenario())


def test_text_keys_mode_types_directly():
    async def scenario():
        backend = FakeBackend()
        async with AppHarness(backend=backend) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='text', text='hello', mode='keys')
            await app.recv_until(ws, 'text_status')
            assert backend.typed == ['hello']
            await ws.close()

    run(scenario())


def test_mic_start_feeds_binary_frames():
    async def scenario():
        audio = FakeAudio()
        async with AppHarness(audio=audio) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            # Binary frame before mic_start must be ignored, not crash
            await ws.send(b'\x01\x00\x01')
            await app.send(ws, type='mic_start', rate=48000, channels=1, format='pcm_s16le')
            status = await app.recv_until(ws, 'audio_status')
            assert status['area'] == 'mic'
            assert audio.mic_rate == 48000
            await ws.send(b'\x01\x01\x00\x02\x00')  # header 1 + two s16 samples
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert audio.mic_stream.fed == [b'\x01\x00\x02\x00']
            await app.send(ws, type='mic_stop')
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert audio.mic_stream.stopped is True
            await ws.close()

    run(scenario())


def test_mic_binary_validation():
    async def scenario():
        audio = FakeAudio()
        async with AppHarness(audio=audio) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='mic_start', rate=48000, channels=1, format='pcm_s16le')
            await app.recv_until(ws, 'audio_status')
            await ws.send(b'\x02\x00\x01')      # wrong header
            await ws.send(b'\x01\x00')          # too short
            await ws.send(b'\x01\x01\x00\x02')  # even length (no header parity)
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            assert audio.mic_stream.fed == []
            await ws.close()

    run(scenario())


def test_mic_error_is_reported_to_client():
    async def scenario():
        audio = FakeAudio(mic_error='no pulse')
        async with AppHarness(audio=audio) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='mic_start', rate=999999)
            err = await app.recv_until(ws, 'error')
            assert err['area'] == 'mic' and 'no pulse' in err['message']
            await ws.close()

    run(scenario())


def test_speaker_start_sends_format_and_frames():
    async def scenario():
        audio = FakeAudio()
        async with AppHarness(audio=audio) as app:
            ws = await websockets.connect(app.url())
            await ws.send(json.dumps({'type': 'auth', 'token': 'testtoken123', 'version': 1,
                                      'client_id': 'b' * 32}))
            await app.recv_json(ws)  # hello
            await app.send(ws, type='speaker_start')
            fmt = await app.recv_until(ws, 'speaker_format')
            assert fmt['rate'] == 48000 and fmt['channels'] == 2
            status = await app.recv_until(ws, 'audio_status')
            assert status['area'] == 'speaker'
            frame = await ws.recv()
            assert isinstance(frame, bytes) and frame[:1] == b'\x02'
            assert len(frame) == 1 + 80
            await app.send(ws, type='speaker_stop')
            await app.send(ws, type='ping')
            await app.recv_until(ws, 'pong')
            await ws.close()

    run(scenario())


def test_second_controller_with_same_id_replaces_first():
    async def scenario():
        async with AppHarness() as app:
            first = await app.connect(client_id='c' * 32)
            await app.recv_json(first)  # hello
            second = await app.connect(client_id='c' * 32)
            hello2 = await app.recv_json(second)
            assert hello2['type'] == 'hello'
            await first.wait_closed()
            assert first.close_code == 1012
            await second.close()

    run(scenario())


def test_second_controller_other_id_rejected():
    async def scenario():
        async with AppHarness() as app:
            first = await app.connect(client_id='c' * 32)
            await app.recv_json(first)
            second = await app.connect(client_id='d' * 32)
            msg = json.loads(await second.recv())
            assert msg['type'] == 'error'
            assert 'Another controller' in msg['message']
            import asyncio

            await asyncio.wait_for(second.wait_closed(), 5)
            assert second.close_code == 1008
            await first.close()

    run(scenario())


def test_disconnect_releases_inputs_and_audio():
    async def scenario():
        backend = FakeBackend()
        audio = FakeAudio()
        async with AppHarness(backend=backend, audio=audio) as app:
            ws = await app.connect()
            await app.recv_json(ws)
            await app.send(ws, type='key', code='ControlLeft', down=True)
            await app.send(ws, type='mic_start', rate=48000)
            await app.recv_until(ws, 'audio_status')
            await ws.close()
            await app._srv.wait_closed() if False else None
            import asyncio

            await asyncio.sleep(0.1)
            assert backend.keys_released == [('key', 'ControlLeft')]
            assert audio.mic_stream.stopped is True
            assert app.server.active is None

    run(scenario())


def test_http_ui_and_404():
    async def scenario():
        async with AppHarness() as app:
            def http_calls():
                import http.client

                # websockets closes the connection after each HTTP response
                conn = http.client.HTTPConnection('127.0.0.1', app.port, timeout=10)
                conn.request('GET', '/')
                resp = conn.getresponse()
                body = resp.read()
                assert resp.status == 200
                assert resp.headers['Content-Type'].startswith('text/html')
                assert b'Peripheral' in body and b'moob' in body
                conn.close()

                conn = http.client.HTTPConnection('127.0.0.1', app.port, timeout=10)
                conn.request('GET', '/nope')
                resp404 = conn.getresponse()
                resp404.read()
                assert resp404.status == 404
                conn.close()

            # blocking HTTP client must run off the event loop
            import asyncio

            await asyncio.to_thread(http_calls)

    run(scenario())


def test_http_alias_paths():
    async def scenario():
        async with AppHarness() as app:
            def http_alias():
                import http.client

                for path in ('/moob.html', '/keyboard-remote.html', '/peripheral-remote.html'):
                    conn = http.client.HTTPConnection('127.0.0.1', app.port, timeout=10)
                    conn.request('GET', path)
                    resp = conn.getresponse()
                    resp.read()
                    assert resp.status == 200, path
                    conn.close()

            import asyncio

            await asyncio.to_thread(http_alias)

    run(scenario())
