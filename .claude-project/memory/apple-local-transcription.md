---
name: apple-local-transcription
description: Apple adapter configuration and update semantics
type: project
created: 2026-09-14
---

Apple uses the Rust importer `rust/stt-apple` (v0.5.0, 2026-12-09; replaced the Python+MLX `import.py`):
Cohere Transcribe 2 via CrispASR, speaker labels via sherpa-onnx (pyannote seg + CAM++, threshold 0.9), summaries
written by Claude through `stt-apple summary`. Configuration comes from `APPLE_STT_INPUT`, `APPLE_STT_OUT`,
`APPLE_STT_MODEL`, `APPLE_STT_CRISPASR` or CLI options;
the adapter does not automatically load `.env`.

**Why:** Recording privacy and reproducible local operation without an account or remote STT service.

**How to apply:** Preserve source read-only access, hash deduplication, output locking,
and manual-note protection even with `--force`. Retain output state. Do not describe
file names/mtime as actual Apple titles/recording dates. Tests run with
`cd rust/stt-apple && cargo test` without private recordings. cron must pass `cp -c` clones with `--source-root` (TCC).
