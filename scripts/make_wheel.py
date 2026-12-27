#!/usr/bin/env python3
"""Build a binary-in-wheel distribution of moob (the uv pattern: the wheel
carries the prebuilt Rust binary; a tiny pure-Python shim execs it).

Usage:
    python scripts/make_wheel.py --binary <path-to-moob> --tag <platform-tag>
        [--universal aarch64:<path> x86_64:<path>] [--dist <outdir>]

Platform tags (PEP 425, no abi since there is no C extension):
    manylinux_2_28_x86_64 / musllinux_1_2_x86_64 / manylinux_2_28_aarch64 /
    musllinux_1_2_aarch64 / win_amd64 / win_arm64 / macosx_11_0_arm64 /
    macosx_10_12_x86_64 / macosx_11_0_universal2
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import os
import re
import stat
import sys
import zipfile

NAME = "moob"
SUMMARY = (
    "Use your phone as a wireless keyboard, touchpad, media remote, microphone "
    "and file manager for your computer (Wayland/X11/macOS/Windows)"
)
DESCRIPTION = """\
# moob

Use your phone as a wireless keyboard, touchpad, media remote, microphone and
file manager for your computer over the LAN — a single static Rust binary with
zero runtime dependencies, protocol-compatible with the v1 web UI.

```bash
uvx moob serve --host 0.0.0.0 --virtual-mic --system-audio
```

Scan the QR code shown in the terminal with your phone, done.
"""

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PY_DIR = os.path.join(HERE, "python")


def cargo_version() -> str:
    """Single source of truth for the wheel version is Cargo.toml."""
    text = open(os.path.join(HERE, "Cargo.toml"), encoding="utf-8").read()
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    if not m:
        sys.exit("make_wheel: cannot read `version` from Cargo.toml")
    return m.group(1)


def add_file(zf: zipfile.ZipFile, arcname: str, data: bytes, mode: int = 0o644) -> str:
    info = zipfile.ZipInfo(arcname, (2026, 1, 1, 0, 0, 0))
    info.external_attr = (stat.S_IFREG | mode) << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    zf.writestr(info, data)
    digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode()
    return f"{arcname},{digest},{len(data)}"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", help="path to the native binary (single-arch wheel)")
    ap.add_argument("--tag", help="platform tag, e.g. manylinux_2_28_x86_64")
    ap.add_argument(
        "--universal",
        action="append",
        default=[],
        metavar="ARCH:PATH",
        help="extra arch:binary pairs merged into one wheel (macOS universal)",
    )
    ap.add_argument("--dist", default="dist", help="output directory")
    args = ap.parse_args()

    binaries: list[tuple[str, str]] = []
    if args.binary:
        binaries.append(("moob", args.binary))
    for pair in args.universal:
        arch, p = pair.split(":", 1)
        binaries.append((f"moob-{arch}", p))
    if not binaries or not args.tag:
        ap.error("--binary and --tag are required (or --universal + --tag)")

    VERSION = cargo_version()

    outdir = os.path.abspath(os.path.join(HERE, args.dist))
    os.makedirs(outdir, exist_ok=True)
    wheel = os.path.join(outdir, f"{NAME}-{VERSION}-py3-none-{args.tag}.whl")

    records: list[str] = []
    with zipfile.ZipFile(wheel, "w", zipfile.ZIP_DEFLATED) as zf:
        # pure-Python shim (with __version__ patched to match Cargo.toml)
        for fname in ("__init__.py", "__main__.py", "_bin.py"):
            data = open(os.path.join(PY_DIR, "moob", fname), "rb").read()
            if fname == "__init__.py":
                data = re.sub(
                    rb'__version__\s*=\s*"[^"]*"',
                    f'__version__ = "{VERSION}"'.encode(),
                    data,
                )
            records.append(add_file(zf, f"moob/{fname}", data))
        # native binaries
        for arc, src in binaries:
            with open(src, "rb") as fh:
                data = fh.read()
            mode = 0o755 if os.name != "nt" or not src.endswith(".exe") else 0o644
            records.append(add_file(zf, f"moob/bin/{arc}", data, mode=mode))
        # dist-info
        metadata = "\n".join(
            [
                "Metadata-Version: 2.2",
                f"Name: {NAME}",
                f"Version: {VERSION}",
                f"Summary: {SUMMARY}",
                "Author: Mohammadreza Amani",
                "License: MIT",
                "Project-URL: Homepage, https://github.com/mohammadrezaamani/moob",
                "Project-URL: Issues, https://github.com/mohammadrezaamani/moob/issues",
                "Project-URL: Changelog, https://github.com/mohammadrezaamani/moob/blob/main/CHANGELOG.md",
                "Requires-Python: >=3.8",
                "Classifier: Development Status :: 5 - Production/Stable",
                "Classifier: Environment :: X11 Applications",
                "Classifier: Intended Audience :: End Users/Desktop",
                "Classifier: Operating System :: POSIX :: Linux",
                "Classifier: Operating System :: MacOS",
                "Classifier: Operating System :: Microsoft :: Windows",
                "Classifier: Topic :: Multimedia :: Sound/Audio",
                "Classifier: Topic :: System :: Networking",
                "Classifier: Topic :: Utilities",
                "Description-Content-Type: text/markdown",
                "",
                DESCRIPTION,
            ]
        ).encode()
        records.append(add_file(zf, f"{NAME}-{VERSION}.dist-info/METADATA", metadata))
        wheel_meta = (
            "Wheel-Version: 1.0\n"
            "Generator: moob-make-wheel\n"
            "Root-Is-Purelib: false\n"
            f"Tag: py3-none-{args.tag}\n"
        ).encode()
        records.append(add_file(zf, f"{NAME}-{VERSION}.dist-info/WHEEL", wheel_meta))
        entry_points = (
            "[console_scripts]\n"
            "moob = moob.__main__:main\n"
        ).encode()
        records.append(add_file(zf, f"{NAME}-{VERSION}.dist-info/entry_points.txt", entry_points))
        records.append(add_file(zf, f"{NAME}-{VERSION}.dist-info/top_level.txt", b"moob\n"))
        license = open(os.path.join(HERE, "LICENSE"), "rb").read()
        records.append(add_file(zf, f"{NAME}-{VERSION}.dist-info/licenses/LICENSE", license))
        records.append("")
        record_data = "\n".join(records).encode()
        records[-1] = f"{NAME}-{VERSION}.dist-info/RECORD,,"
        zf.writestr(
            f"{NAME}-{VERSION}.dist-info/RECORD",
            "\n".join(records),
        )
    size = os.path.getsize(wheel)
    print(f"wrote {wheel} ({size / 1_000_000:.1f} MB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
