# Optional DeepFilterNet3 engine (local inference)

Pinned standard model, upstream DeepFilterNet tag v0.5.6. Source archive:
https://codeload.github.com/Rikorose/DeepFilterNet/tar.gz/refs/tags/v0.5.6
SHA256 `0f9a219d06c404bc4200f228e7e224f108cbbca04d7227a6de7d2ce974c2f579`.
Model (inside that archive) `models/DeepFilterNet3_onnx.tar.gz`, 7,983,136
bytes; SHA256 `c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616`.
The standard model was selected over the heavier LL variant after a synthetic
benchmark. Both upstream code and weights are offered under MIT OR Apache-2.0
(see included upstream licenses and https://github.com/Rikorose/DeepFilterNet/issues/697).
Reference: https://arxiv.org/abs/2305.08227. Preserve copyright, chosen
license and transitive crate notices on binary redistribution; see Cargo.lock.
Do not publish an executable before the platform-specific QA and license audit.

## Reproducible staging/build (Windows x64)

No downloaded source or binary is tracked in this repo. Download the pinned
archive to a temporary path; stage it with Python 3.9+ (rejects incorrect bytes,
extracts only known source/weight files, removes unused training-only HDF5 git
dependency and applies the specific digital-silence patch). The stage path
must not exist yet. Install Rust MSVC x64 toolchain with Visual Studio Build
Tools; use pinned Rust **1.100.1** for matching dependency compilation (the
tested Linux compiler). Run from this directory in PowerShell:

```powershell
$archive = "$env:TEMP\deepfilternet-v0.5.6.tar.gz"
Invoke-WebRequest -Uri "https://codeload.github.com/Rikorose/DeepFilterNet/tar.gz/refs/tags/v0.5.6" -OutFile $archive
$stage = "$env:TEMP\soulbot-dfn3-staging"
python .\prepare.py $archive $stage
cargo +1.100.1 build --release --locked --manifest-path "$stage\worker\Cargo.toml"
Get-FileHash "$stage\worker\target\release\soulbot-dfn3-worker.exe" -Algorithm SHA256
Get-FileHash "$stage\DeepFilterNet-0.5.6\models\DeepFilterNet3_onnx.tar.gz" -Algorithm SHA256
```

The build-time network access is only source and locked registry dependencies;
runtime has no dependency download or cloud request. Repeat with cargo
`--offline` once the locked dependencies are cached. Executable output SHA is
platform/build-specific. Add that exact SHA to the app's trusted signed
package manifest after native testing; never accept an unverified executable
or a user-provided hash. Put the executable, model and notices together in an
app-managed installation directory not writable by untrusted processes. Neither
model path nor worker executable is a setting. Feed `DeepFilter::start` the
fixed manifest digest. The packaging process should include transitive crate
licenses, verified on Windows for the actual feature graph. Do not treat
a plain locked build as proof of byte-identical reproducibility across
different compilers, linkers and stage paths.

The silence patch removes an upstream early return at quiet frames, otherwise
delayed tails are truncated and recurrent history fails to advance. Thresholds
force both model decoders to run for every frame; max attenuation is 30dB.
It is intentionally separate from Soulbot's VAD and AEC.

See [protocol and integration contract](PROTOCOL.md). Use one persistent
worker per active authorized source on a dedicated bounded DSP task.
A 20ms Opus frame can be sent in one two-frame call. For a local microphone
already resampled to 48k mono, send one frame at a time; don't add IPC to
the real-time browser/audio callback. If unsupported or saturated, fall back
without replaying stale audio and report actual filter state in the app.
Initially make the feature optional until native route tests pass.

## Qualification so far

Cloud-only Linux test of upstream standard model: 1,018 synthetic frames,
average compute 0.648 ms/frame, p95 pipe round-trip 0.971ms, p99 1.535ms;
aligned delay 30ms; idle noise reduced by 28.07dB. The heavier 10ms-delay
model consumed 4.4× more CPU and was less effective on this synthetic sample.
These aren't Windows or real microphone/Discord benchmarks. The packaged
protocol worker was separately tested for deterministic reset, batching and
digital silence. Timing depends on CPU, model contention and native pipeline.
