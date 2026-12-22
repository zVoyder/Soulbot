# Optional Linnet English speech

Upstream: VoxRT/LinnetTTS v0.3.0 (Apache-2.0, LICENSE and NOTICE included).
Source archive: https://codeload.github.com/VoxRT/LinnetTTS/tar.gz/refs/tags/v0.3.0
SHA-256: `29ea2e453c2d0e06e8ca48db335f9d029258ad2e2143577241ab783457d2fe34`.

The Soulbot adapter is a separate, persistent private stdio process, with the
same bounded PCM16LE 24 kHz mono protocol as the native Qwen adapter. It loads
the pinned model and two named English voice states once; it accepts no remote
paths, audio uploads, arbitrary model/voice paths or network requests. There is
no local voice-cloning encoder in the upstream release. Do not present Linnet
as multilingual or a local voice-clone engine.

Build from a separately acquired and verified local upstream archive:
```console
python tools/build-linnet-runtime.py <source-archive.tar.gz> <new-stage-directory>
```
The pinned independent Cargo.lock reflects the version actually used for the
first cloud source build. No model is downloaded by the build script. The
model catalogue provides a single 83 MB optional weight pack including both
named voices, immutable HF revision and per-file SHA-256, license and notice.
No weights or user data belong in the Windows installer.

Native qualification:
```console
cargo test --locked --manifest-path rust-core/Cargo.toml --features catalogue,profiles,archive --test linnet_qualification -- --ignored --nocapture
```
Provide SOULBOT_TEST_LINNET_BIN, SOULBOT_TEST_LINNET_WEIGHTS,
SOULBOT_TEST_LINNET_TOKENIZER, SOULBOT_TEST_LINNET_CACHE as verified local absolute
paths. The ignored test verifies the actual native transport with streaming,
cancellation and subsequent recovery. The first cloud synthetic benchmark
produced first PCM in 15–22 ms after model warm-up; this is not a Windows,
end-to-end, or conversational latency claim.

Only after actual Windows x64 qualified runtime and audio tests, stage the
exact exe plus LICENSE and NOTICE into `provisioned/engines/linnet/` and set
`SOULBOT_LINNET_TESTED=1` for the desktop build. With no qualified executable,
Linnet is deliberately unavailable in the app.
