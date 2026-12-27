"""Runtime configuration shared by all modules."""
from __future__ import annotations

import secrets
from dataclasses import dataclass


@dataclass(slots=True)
class Config:
    host: str = '127.0.0.1'
    port: int = 8765
    advertise_host: str | None = None
    qr_file: str | None = None
    no_qr: bool = False
    token: str | None = None
    cert: str | None = None
    key: str | None = None
    html: str | None = None
    uinput: bool = False
    x11: bool = False
    virtual_mic: bool = False
    system_audio: bool = False
    mic_out: str | None = None
    speaker_in: str | None = None
    speaker_rate: int = 48000
    speaker_channels: int = 2
    resolved_token: str = ''

    @classmethod
    def from_args(cls, args) -> Config:
        cfg = cls(
            host=args.host,
            port=args.port,
            advertise_host=args.advertise_host,
            qr_file=args.qr_file,
            no_qr=args.no_qr,
            token=args.token,
            cert=args.cert,
            key=args.key,
            html=args.html,
            uinput=args.uinput,
            x11=args.x11,
            virtual_mic=args.virtual_mic,
            system_audio=args.system_audio,
            mic_out=args.mic_out,
            speaker_in=args.speaker_in,
            speaker_rate=args.speaker_rate,
            speaker_channels=args.speaker_channels,
        )
        cfg.resolved_token = args.token or secrets.token_urlsafe(18)
        return cfg

    @property
    def mic_ready(self) -> bool:
        return self.virtual_mic or self.mic_out is not None

    @property
    def speaker_ready(self) -> bool:
        return self.system_audio or self.speaker_in is not None
