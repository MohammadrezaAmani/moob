# Changelog

## 2.1.1 — file manager UI, rebuilt again (for real this time)

### File manager

- `/files.html` was rewritten from scratch as a **mobile-first, one-hand
  interface**: sticky breadcrumb bar, action chips, bottom-sheets instead of
  cramped panels, big touch targets, light/dark theme, SVG icons per file type
- Everything works from the phone: browse (server-side sort, dirs first),
  edit (line numbers, encoding picker with Windows-1256 re-read, Ctrl/Cmd+S,
  dirty-state guard, read-only mode for oversized files so nothing is ever
  truncated by a save), preview images/video/audio/PDF inline (Range-aware),
  upload files or whole folders (picker **and** drag & drop) with a live
  upload manager (progress, per-file and bulk cancel, no half-written files),
  download single files or **multi-select/folder ZIP**, parallel folder-size
  calculation, name search (substring or glob), content search (text/regex,
  case toggle, include patterns) with jump-to-line
- New file/folder, rename, copy and move with a folder destination picker,
  single or multi-select delete — all through the same WebSocket protocol, so
  older phones keep working

### The standalone files.html finally works

- The release artifact could talk to the API only when served by moob itself;
  opened from disk (or another origin) every HTTP call was blocked by CORS.
  The files API now serves proper CORS headers (preflight + expose), and the
  UI derives its HTTP base from the `#endpoint=` — so the standalone copy is
  now fully functional
- Regression test for the CORS contract (`cors_lets_standalone_ui_reach_the_api`)

### Release pipeline fixes

- The Linux musl jobs failed at "wheel sanity": `pip install dist/*x86_64*.whl`
  matches **both** the manylinux and musllinux wheels, and a musllinux wheel
  can never install on a glibc runner (aarch64 wheels not at all on an x86_64
  runner). Wheels are now verified the way pip itself would:
  - x86_64: install the manylinux wheel and run it, then unpack the musllinux
    wheel with `--platform/--target` and execute the exact binary it ships
  - aarch64: unpack both wheels like pip would and run the shipped static
    binaries under qemu (`qemu-user-static`)
- `ci.yml`'s wheel smoke test now builds **both** tags and verifies both, so
  this class of failure is caught on PRs, not only during a release
- The version job also treats a leftover tag (e.g. from a failed manual
  attempt) as "already released", and the PyPI upload is no longer allowed to
  block the GitHub Release when a version was already published by a
  partially-failed run

## 2.1.0 — file manager redesign, push-to-release, macOS build fix

### File manager (new UI)

- The `/files.html` page was rebuilt from scratch: a proper two-pane desktop
  layout that collapses to a clean mobile list, matching the receiver UI's
  design system (same themes, SVG icons, cards) instead of the old emoji table
- Files grid/list with folder-first ordering, sort menu, inline breadcrumbs,
  multi-select with a bottom action bar, context menu (long-press on phones,
  right-click on desktop)
- Rebuilt editor: line numbers, syntax highlighting for common languages,
  in-file search, go-to-line, wrap toggle, encoding picker, dirty-state guard,
  Tab/Shift-Tab indent and Ctrl/Cmd+S
- Search panel (name, content, regex, glob include), uploads with live
  progress/speed/cancel, drag & drop whole folders, folder ZIP download,
  folder sizes — all on the same WebSocket protocol, so v2.0 phones keep working

### Releases

- **Pushing to `main` now releases by itself**: tests run, the patch version is
  auto-bumped when the current one was already released, all platform binaries
  and wheels are built, and the GitHub Release + PyPI publish happen with no
  manual tag step
- Wheels take their version from `Cargo.toml` (the one place a version lives);
  `python/moob.__version__` is generated from it at build time

### Fixes

- macOS: link `AudioToolbox` alongside `AudioUnit` — `AudioUnitStart`/`Stop`
  no longer resolve from `AudioUnit` alone on newer SDKs, which broke the
  macOS CI build
- Linux musl release job: checksum step ran in the wrong directory and failed
  with `No such file or directory`
- All compiler warnings cleaned up (unused imports/fields, dead code, FFI
  naming); CI treats warnings as errors again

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
