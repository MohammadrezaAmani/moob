"""moob — phone as wireless keyboard, touchpad, media remote, microphone and
file manager for your computer. This Python package ships the prebuilt Rust
binary; running `moob` / `python -m moob` executes it directly."""

__version__ = "2.0.0"
__all__ = ["main", "__version__"]


def main() -> int:
    """Run the bundled moob binary with the current argv (and return its code)."""
    import os
    import sys

    from . import _bin

    exe = _bin.path()
    if exe is None:
        print(
            "moob: bundled binary is missing for this platform. "
            "Reinstall the package (pip install --force-reinstall moob).",
            file=sys.stderr,
        )
        return 127
    argv = [exe, *sys.argv[1:]]
    if os.name == "nt":
        import subprocess

        return subprocess.call(argv)
    os.execv(exe, argv)  # never returns on unix
