# Changelog

Until 1.0.0, a new minor version (0.2) can break existing code, and a new patch version (0.1.1) can't.

## 0.1.0

The first version.

- `Resampler` converts one channel to 44.1 or 48 kHz, from rates up to 192 kHz, and from 48 to 16 kHz.
- `Full` is clean everywhere, and `LowLatency` is for live audio.
- `Channels` converts stereo and more.
- `convert!` adds other rates and qualities.
