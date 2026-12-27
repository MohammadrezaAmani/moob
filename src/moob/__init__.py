"""moob: use your phone as a keyboard, touchpad, media remote and microphone.

Receiver for the bundled web client (served at http://HOST:PORT/). Wire protocol v1:
JSON control messages plus PCM16LE audio frames, authenticated with a pairing token.
"""
from __future__ import annotations

__version__ = "1.0.0"
__all__ = ["__version__"]
