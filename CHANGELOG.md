# Changelog

## 1.0.0 — 2025-12-27

### First packaged release (from Peripheral receiver v3)

- **Name**: the project is published as `moob` — short to type: `moob serve`.
- **Package**: `moob` on PyPI — installable with `uvx moob`,
  `uv tool install moob`, `pipx install moob` or `pip` inside a venv.
- **Embedded UI**: the Persian RTL control page is bundled and served from the receiver
  itself at `http://HOST:PORT/` (no GitHub Pages or separate file needed anymore).
- **New `doctor` subcommand**: detects the distribution (Fedora/dnf, Debian/apt,
  Arch/pacman, openSUSE/zypper, Alpine/apk, macOS/brew) and prints the exact
  install command for every missing system dependency; `--json` for scripts.
  The server startup runs the same check and explains what is missing per system.
- **Wayland (Fedora default)**: automatic uinput backend with precise one-time
  setup commands (modprobe, udev rule, input group) — X11 falls back to XTEST
  (python-xlib) with pynput as the last resort; macOS/Windows use pynput.
- **Audio**: `--virtual-mic` builds a PipeWire/PulseAudio null sink + remap source
  ("Peripheral_Remote_Microphone"); `--system-audio` streams the default sink
  monitor; optional PortAudio (`[audio]` extra) routes via `--mic-out`/`--speaker-in`.
- **CLI compatibility**: all previous flags still work (`--host`, `--virtual-mic`,
  `--system-audio`, `--cert/--key`, `--list-audio`, `--uinput`, `--x11`,
  `--token`, `--advertise-host`, `--qr-file`, `--no-qr`, `--mic-out`,
  `--speaker-in`, `--speaker-rate`, `--speaker-channels`). The removed
  `--qr-url`/`--html`-required workflow is replaced by the embedded UI
  (`--html` still overrides the page if you need a custom one).
- **Protocol (v1) preserved**: token auth + single-controller replacement,
  key/mouse/scroll/text (paste, terminal, keys) events, PCM16LE audio frames
  (0x01 mic / 0x02 speaker), ping/pong, release_all, text_status/audio_status/error.
- **Tests**: 55 tests including a live server integration suite and an X11
  injection verification; GitHub Actions CI on Python 3.10–3.13 plus a
  Fedora container smoke job.
- **Release pipeline**: `release.yml` builds wheel+sdist, runs twine check,
  publishes to PyPI via Trusted Publishing (OIDC) and attaches artifacts to
  the GitHub Release.
