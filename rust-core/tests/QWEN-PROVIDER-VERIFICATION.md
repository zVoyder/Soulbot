# Qwen transport and managed Windows package gate

The new Rust transport and Python worker are **not wired into the desktop catalogue yet**. Until
a verified managed runtime is present, Qwen must report Not installed; do not present this as a
selectable voice that silently runs Piper. Existing Whisper/Piper choices keep working independently.

## Enable the transport in the core build

Use the existing serde_json and base64 dependencies:

```rust
#[cfg(all(feature = "native-http", feature = "profiles"))]
pub mod qwen_provider;
```

Use one QwenSpeechWorker per selected speech capability for each explicit Talk/voice session.
Call warm and transcribe/synthesize from a blocking thread. Stop permanently closes that instance;
use a new worker on the next explicitly armed session. Propagate the Talk cancellation flag and
also keep the existing coordinator's cross-generation fence: the last stop can race the IPC return.
The Rust worker removes the process environment (except system directory on Windows) and uses only
bounded pipes, not a network port. Offline flags are not an OS network policy.

## Ship one action per selectable profile

1. Build separate signed/hash-pinned Windows packages for the ASR and TTS provider. Provision a
   pinned official CPython x64 runtime alongside each; isolate them by Python import roots because
   Qwen ASR and TTS use incompatible Transformers requirements. Use a release build image/CI to lock
   official CPU or explicitly validated CUDA wheels and verify every selected archive hash before
   assembling a read-only runtime tree. Record Python, Torch, Qwen wheel version, Windows ABI,
   dependency versions and licenses. Never invoke global pip or ask the user for terminal setup.
2. The package catalogue links a verified provider/runtime archive and an official pinned model
   revision. A single explicit UI click downloads both to app-local staging, verifies every file,
   and promotes atomically. A user cancel or disk-space failure leaves no installed marker.
   Keep one common TTS runtime for both CustomVoice profiles and one separate ASR runtime.
3. For the first Windows package require successful isolated on-device import and a synthetic
   offline warm/inference probe at identical ABI, a strict license/notice audit, and fully verified
   model+tokenizer assets. No hidden dependency bootstrapping in worker startup. Receive durations
   and pinned checksums rather than model-generated outbound requests. Existing Whisper/Piper stays
   the default until a user explicitly selects a verified Qwen profile.
4. The early transport does not enforce an OS-level network sandbox or a Windows child Job Object.
   Test networking disabled and clean runtime while validating shipping. While Qwen is still
   an experimental provider, setup must fail closed for missing approved paths; no raw paths/cmd
   fields in end-user UI. Do not retain input WAV, transcript or diagnostic payload by default.

## What the current test actually exercises

```sh
cargo test --locked --manifest-path rust-core/Cargo.toml --features native-http,profiles --test qwen_provider
```

The Unix test uses a real local Python **synthetic worker**, not model inference. It asserts the
same process can service two turns, isolates the passed environment, drops malformed/stale frames,
terminates on cancel/timeout and restarts for the subsequent turn, validates PCM16 output and
rejects unsupported text/voice options. Windows-native real-model performance, process containment,
runtime locking and user experience are not established by these tests.
