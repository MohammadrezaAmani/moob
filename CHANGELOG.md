# Changelog

## 2.0.0 — complete Rust rewrite

The whole receiver is now a single static Rust binary with **zero runtime
dependencies**, protocol-compatible with the v1 web UI (phones with the old UI
bookmark keep working without any change).

### Speed

- Multi-threaded runtime; input injection runs on the event path with no copies
- WebSocket ping p50: **0.03 ms**, ~170,000 input events/s, chunked uploads at
  **~400 MB/s** (was interpreter-bound in v1)
- File operations now run in parallel on the blocking pool (folder sizes,
  name/content searches, whole-tree walks)
- Streamed ZIP stays ~constant memory and gains zip64 (single entries and
  archives above 4 GB)
- See [docs/BENCHMARKS.md](docs/BENCHMARKS.md) for measured numbers

### New platforms and audio routes

- Windows: microphone playback works out of the box via WASAPI (no PortAudio, no
  extra install); system-audio loopback (`--system-audio`) with no drivers;
  native Unicode typing (KEYEVENTF_UNICODE, no PowerShell round trip)
- macOS: native CoreAudio playback, CGEvent input with native Unicode typing,
  media keys via NX system events, accessibility checked at startup with the
  exact fix shown
- Linux: ALSA is loaded with `dlopen` at runtime — on systems without alsa-lib
  audio degrades gracefully with the install hint instead of failing to start;
  the v1 PipeWire/PulseAudio routes (virtual mic, system monitor) are kept
  byte-for-byte compatible
- Static musl builds for Linux x64/ARM64 run on every distribution including
  Alpine, Raspberry Pi OS and Termux

### Packaging

- Binary-in-wheel distributions for every platform: `pip install moob` /
  `uvx moob` / `python -m moob` now launch the native binary (no CPython
  extension, no abi matrix — one wheel per platform)
- Same release pipeline: tag → build all platforms → PyPI (Trusted Publishing)
  + GitHub Release with binaries and checksums
- `--no-input` flag for headless file-manager-only servers

### Under the hood (parity kept)

- Same WebSocket protocol (auth/hello/ping/files.*), same chunked uploads with
  acks, same file manager HTTP API and JSON shapes, same encodings chain
  (UTF-8 / Windows-1256 / Windows-1252 / Latin-1), same ZIP semantics
  (stored media, `(1)` dedup, UTF-8 names), same single-controller rules with
  reconnect kick (1012)
- `moob doctor` keeps printing exact per-distro install commands
- TLS (`--cert/--key`) is now built in via rustls (no OpenSSL); can be compiled
  out with `--no-default-features` for a smaller binary

## 1.1.0

- File manager: browse/edit/upload/download (folder ZIP streaming), name and
  content search (regex), folder sizes, Windows-1256 aware editor
- `--files-root` sandbox, `--no-files`
- Doctor: per-distro install commands

## 1.0.0

- Rename to `moob`, trusted publishing, Wayland uinput backend

## earlier

- keyboard-remote → Peripheral → moob: keyboard, touchpad, media remote,
  microphone, clipboard paste for Unicode, TLS support
