# Optional Pocket TTS on Windows

Official runtime tag v4.0.1; the vendor archive filename contains 3.3.0.
Use the known official ZIP documented in tools/windows-engine-layout.json.
Run `python tools/stage-pocket-runtime.py <archive> <new-stage-directory>`.
The script checks exact archive, executable and MIT license fingerprints.
Stage the verified directory as `provisioned/engines/pocket-tts/`.
Compile with `SOULBOT_POCKET_TTS_TESTED=1` only after successful native
qualification of the exact integration; unqualified releases hide this voice.

The optional Italian Giovanni model package is independently pinned and
verified when the user explicitly downloads it. Weights and personal data
are never included in the installer. The adapter launches the official local
CLI with a fixed local-only config and named voice, no HTTP server or cloning,
normalizes Italian Unicode to NFC, bounds waveform length and kills the
child on interruption. Both the original and released stream header
sentinels are validated.

Native test: `cargo test --locked --manifest-path rust-core/Cargo.toml --features catalogue,profiles,archive --test pocket_qualification -- --ignored --nocapture`.
Set SOULBOT_TEST_POCKET_BIN to the verified exe, SOULBOT_TEST_POCKET_MODEL to the
verified package's languages/italian directory (with embeddings/giovanni.safetensors),
and SOULBOT_TEST_POCKET_CACHE to an isolated local cache.

Initial Windows official CLI and framed adapter: first PCM around 314–330 ms
cold on the test PC, Italian NFC fixtures correctly transcribed 3/3 by
independent local ASR. Not a complete conversation latency or formal listening test.
