"""Audio routing.

Two native Linux routes via PipeWire/PulseAudio tools (no PortAudio needed):

* ``--virtual-mic``  : creates a null sink plus a remap-source, so phone audio
  shows up as a real microphone ("Peripheral Remote Microphone").
* ``--system-audio`` : records the monitor of the default output sink and
  streams it to the phone.

A PortAudio (``sounddevice``) fallback exists for ``--mic-out``/``--speaker-in``
explicit device routes and non-Linux systems (install with
``pip install moob[audio]``).
"""
from __future__ import annotations

import asyncio
import os
import shutil
import subprocess
from collections.abc import AsyncIterator, Callable
from contextlib import suppress

from .config import Config

PULSE_FIX = ('sudo dnf install pulseaudio-utils   # Debian/Ubuntu: sudo apt install pulseaudio-utils')


class AudioError(RuntimeError):
    pass


# --------------------------------------------------------------------------- #
# PipeWire / PulseAudio helpers
# --------------------------------------------------------------------------- #
def pulse(*cmd: str) -> str:
    return subprocess.check_output(['pactl', *cmd], text=True, stderr=subprocess.PIPE).strip()


def pulse_tools_present() -> bool:
    return all(shutil.which(x) for x in ('pactl', 'paplay', 'parec'))


def pulse_ready() -> None:
    if not pulse_tools_present():
        raise AudioError('pulseaudio-utils is missing. ' + PULSE_FIX)
    pulse('info')


class PulseState:
    """Loaded pulse modules owned by this process, unloaded on exit."""

    def __init__(self) -> None:
        self.modules: list[str] = []
        self.sink: str | None = None

    def create_virtual_mic(self) -> str:
        pulse_ready()
        name = 'peripheral_mic_' + str(os.getpid())
        sink = pulse('load-module', 'module-null-sink', 'sink_name=' + name,
                     'sink_properties=device.description=Peripheral_Remote_Mic_Sink',
                     'rate=48000', 'channels=1')
        self.modules.append(sink)
        try:
            module = pulse('load-module', 'module-remap-source', 'master=' + name + '.monitor',
                           'source_name=peripheral_microphone_' + str(os.getpid()),
                           'source_properties=device.description=Peripheral_Remote_Microphone',
                           'channels=1')
            self.modules.append(module)
        except Exception:
            pass  # remap optional; monitor of the sink still works
        return name

    def cleanup(self) -> None:
        for m in reversed(self.modules):
            with suppress(Exception):
                pulse('unload-module', m)
        self.modules.clear()


# --------------------------------------------------------------------------- #
# Streams
# --------------------------------------------------------------------------- #
class MicStream:
    async def feed(self, pcm: bytes) -> None: ...  # pragma: no cover - interface

    async def stop(self) -> None: ...  # pragma: no cover - interface


class SpeakerStream:
    rate: int
    channels: int

    def frames(self) -> AsyncIterator[bytes]: ...  # pragma: no cover - interface

    async def stop(self) -> None: ...  # pragma: no cover - interface


class PulseMicStream(MicStream):
    def __init__(self, proc: asyncio.subprocess.Process, on_error: Callable[[str], None]) -> None:
        self.proc = proc
        self.on_error = on_error
        self.monitor: asyncio.Task | None = None

    async def watch(self) -> None:
        await self.proc.wait()
        if self.proc.returncode is not None:
            self.on_error('Virtual mic audio sink stopped')

    async def feed(self, pcm: bytes) -> None:
        w = self.proc.stdin
        if (self.proc.returncode is None and w is not None and not w.is_closing()
                and w.transport.get_write_buffer_size() < 32000):
            with suppress(BrokenPipeError, ConnectionResetError):
                w.write(pcm)

    async def stop(self) -> None:
        if self.monitor:
            self.monitor.cancel()
            with suppress(asyncio.CancelledError):
                await self.monitor
            self.monitor = None
        if self.proc.returncode is None:
            with suppress(ProcessLookupError):
                self.proc.terminate()
            with suppress(Exception):
                await asyncio.wait_for(self.proc.wait(), 2)
            if self.proc.returncode is None:
                with suppress(ProcessLookupError):
                    self.proc.kill()
                with suppress(Exception):
                    await self.proc.wait()


class PulseSpeakerStream(SpeakerStream):
    def __init__(self, proc: asyncio.subprocess.Process, rate: int, channels: int,
                 on_error: Callable[[str], None]) -> None:
        self.proc = proc
        self.rate = rate
        self.channels = channels
        self.on_error = on_error
        self._gen: AsyncIterator[bytes] | None = None

    async def _run(self) -> AsyncIterator[bytes]:
        count = self.rate // 50 * self.channels * 2
        try:
            while True:
                data = await self.proc.stdout.readexactly(count)
                yield b'\x02' + data
        except asyncio.IncompleteReadError:
            self.on_error('System audio stream stopped')

    def frames(self) -> AsyncIterator[bytes]:
        if self._gen is None:
            self._gen = self._run()
        return self._gen

    async def stop(self) -> None:
        if self.proc.returncode is None:
            with suppress(ProcessLookupError):
                self.proc.terminate()
            with suppress(Exception):
                await asyncio.wait_for(self.proc.wait(), 2)
            if self.proc.returncode is None:
                with suppress(ProcessLookupError):
                    self.proc.kill()
                with suppress(Exception):
                    await self.proc.wait()


class SoundDeviceMicStream(MicStream):
    """PortAudio output stream that plays phone audio into an explicit device."""

    def __init__(self, stream, queue) -> None:
        self.stream = stream
        self.queue = queue
        self.pending = bytearray()

    async def feed(self, pcm: bytes) -> None:
        try:
            self.queue.put_nowait(pcm)
        except Exception:
            with suppress(Exception):
                self.queue.get_nowait()
            with suppress(Exception):
                self.queue.put_nowait(pcm)

    async def stop(self) -> None:
        with suppress(Exception):
            self.stream.abort()
            self.stream.close()
        self.pending.clear()

    def pull(self, need: int) -> bytes:
        while len(self.pending) < need:
            try:
                self.pending.extend(self.queue.get_nowait())
            except Exception:
                break
        data = self.pending[:need]
        del self.pending[:need]
        return bytes(data) + b'\0' * (need - len(data))


class SoundDeviceSpeakerStream(SpeakerStream):
    def __init__(self, stream, queue, rate: int, channels: int) -> None:
        self.stream = stream
        self.queue = queue
        self.rate = rate
        self.channels = channels

    async def _run(self) -> AsyncIterator[bytes]:
        while True:
            yield await self.queue.get()

    def frames(self) -> AsyncIterator[bytes]:
        return self._run()

    async def stop(self) -> None:
        with suppress(Exception):
            self.stream.abort()
            self.stream.close()


# --------------------------------------------------------------------------- #
# Router
# --------------------------------------------------------------------------- #
class AudioRouter:
    """Chooses the pulse or PortAudio route per request based on flags."""

    name = 'audio'

    def __init__(self, config: Config, *, state: PulseState | None = None,
                 on_mic_sink_ready: Callable[[str], None] | None = None) -> None:
        self.config = config
        self.state = state or PulseState()
        self.on_mic_sink_ready = on_mic_sink_ready
        self.sd = self._load_sounddevice()

    @property
    def mic_enabled(self) -> bool:
        return self.config.virtual_mic or self.config.mic_out is not None

    @property
    def speaker_enabled(self) -> bool:
        return self.config.system_audio or self.config.speaker_in is not None

    @staticmethod
    def _load_sounddevice():
        try:
            import sounddevice  # type: ignore

            return sounddevice
        except Exception:
            return None

    def cleanup(self) -> None:
        self.state.cleanup()

    async def start_mic(self, rate: int, on_error: Callable[[str], None]) -> MicStream:
        if not 8000 <= rate <= 192000:
            raise AudioError('Unsupported microphone sample rate')
        if self.config.virtual_mic:
            await asyncio.to_thread(pulse_ready)
            if self.state.sink is None:
                self.state.sink = await asyncio.to_thread(self.state.create_virtual_mic)
                if self.on_mic_sink_ready:
                    self.on_mic_sink_ready(self.state.sink)
            proc = await asyncio.create_subprocess_exec(
                'paplay', '--raw', '--format=s16le', f'--rate={rate}', '--channels=1',
                f'--device={self.state.sink}', '--latency-msec=40',
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.DEVNULL)
            await asyncio.sleep(0.08)
            if proc.returncode is not None:
                raise AudioError('Could not open virtual mic audio sink')
            stream = PulseMicStream(proc, on_error)
            stream.monitor = asyncio.create_task(stream.watch())
            return stream
        if self.sd is None:
            raise AudioError('sounddevice is not installed. '
                             'Use --virtual-mic on Linux, or: pip install moob[audio]')
        if self.config.mic_out is None:
            raise AudioError('Start receiver with --virtual-mic on Linux, '
                             'or pass --mic-out with an explicit virtual audio output')

        import queue

        def device(v):
            if v is None:
                return None
            try:
                return int(v)
            except ValueError:
                return v

        info = self.sd.query_devices(device(self.config.mic_out), 'output')
        if info['max_output_channels'] < 1:
            raise AudioError('Selected microphone route has no output channels')
        q: queue.Queue = queue.Queue(maxsize=12)
        stream_obj = SoundDeviceMicStream(None, q)  # type: ignore[arg-type]

        def callback(outdata, frames, time, status):
            outdata[:] = stream_obj.pull(len(outdata))

        stream = self.sd.RawOutputStream(device=device(self.config.mic_out), samplerate=rate,
                                         channels=1, dtype='int16', callback=callback,
                                         blocksize=0, latency='low')
        stream.start()
        stream_obj.stream = stream
        return stream_obj

    async def start_speaker(self, on_error: Callable[[str], None]) -> SpeakerStream:
        if self.config.system_audio:
            await asyncio.to_thread(pulse_ready)
            sink = await asyncio.to_thread(pulse, 'get-default-sink')
            source = sink + '.monitor'
            rate, channels = self.config.speaker_rate, self.config.speaker_channels
            proc = await asyncio.create_subprocess_exec(
                'parec', '--raw', '--format=s16le', f'--rate={rate}', f'--channels={channels}',
                f'--device={source}', '--latency-msec=40',
                stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
            await asyncio.sleep(0.08)
            if proc.returncode is not None:
                raise AudioError('Could not open default output monitor: ' + source)
            return PulseSpeakerStream(proc, rate, channels, on_error)
        if self.sd is None:
            raise AudioError('sounddevice is not installed. '
                             'Use --system-audio on Linux, or: pip install moob[audio]')
        if self.config.speaker_in is None:
            raise AudioError('Start receiver with --system-audio on Linux, '
                             'or pass --speaker-in with an explicit monitor/loopback device')


        loop = asyncio.get_running_loop()
        q: asyncio.Queue = asyncio.Queue(maxsize=12)

        def device(v):
            if v is None:
                return None
            try:
                return int(v)
            except ValueError:
                return v

        info = self.sd.query_devices(device(self.config.speaker_in), 'input')
        if info['max_input_channels'] < self.config.speaker_channels:
            raise AudioError('Selected audio source has fewer input channels than requested')

        def enqueue(data: bytes) -> None:
            if q.full():
                with suppress(asyncio.QueueEmpty):
                    q.get_nowait()
            with suppress(asyncio.QueueFull):
                q.put_nowait(data)

        def callback(indata, frames, time, status):
            loop.call_soon_threadsafe(enqueue, b'\x02' + bytes(indata))

        stream = self.sd.RawInputStream(
            device=device(self.config.speaker_in), samplerate=self.config.speaker_rate,
            channels=self.config.speaker_channels, dtype='int16',
            blocksize=max(128, self.config.speaker_rate // 50), callback=callback)
        stream.start()
        return SoundDeviceSpeakerStream(stream, q, self.config.speaker_rate,
                                        self.config.speaker_channels)


def list_audio(config: Config) -> str:
    """Human-readable audio device listing: pactl first, PortAudio fallback."""
    if shutil.which('pactl'):
        try:
            sinks = subprocess.check_output(['pactl', 'list', 'short', 'sinks'], text=True).strip()
            sources = subprocess.check_output(['pactl', 'list', 'short', 'sources'], text=True).strip()
            default = pulse('get-default-sink')
            return (f'Default sink: {default}\n\n== Sinks (outputs) ==\n{sinks or "(none)"}\n'
                    f'\n== Sources (inputs) ==\n{sources or "(none)"}\n\n'
                    f'Tip: start with --virtual-mic and select "Peripheral_Remote_Microphone"\n'
                    f'as your microphone in the app; --system-audio streams "{default}.monitor" back.')
        except Exception as exc:
            return f'pactl failed: {exc}'
    try:
        import sounddevice  # type: ignore

        return str(sounddevice.query_devices())
    except Exception as exc:
        raise AudioError('No audio listing tool available. ' + PULSE_FIX
                         + '  —  or: pip install moob[audio]') from exc
