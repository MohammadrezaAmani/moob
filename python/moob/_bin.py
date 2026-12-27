"""Locate the bundled native binary for the current platform."""

import os
import sys


def path() -> "str | None":
    here = os.path.dirname(os.path.abspath(__file__))
    exe = "moob.exe" if os.name == "nt" else "moob"
    cand = os.path.join(here, "bin", exe)
    if os.path.exists(cand):
        return cand
    # universal2/macOS layout keeps arch-specific binaries next to the package
    p = sys.platform
    if p == "darwin":
        for sub in ("moob-arm64", "moob-x86_64"):
            cand = os.path.join(here, "bin", sub)
            if os.path.exists(cand):
                return cand
    return None
