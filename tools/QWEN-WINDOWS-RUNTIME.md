# Managed optional Qwen speech packages for Windows

**Feature gate:** the desktop only displays Qwen presets after runtime + model
verification. An ordinary build has no trusted Qwen runtime pin, so no Qwen
package, voice, or ASR option is advertised as available. Existing Whisper and
Piper remain selectable; Turbo is an independent, supported Whisper pack.

## Pinned inputs verified so far

| Input | Evidence |
|---|---|
| [Official CPython 3.13.14 x64 embeddable ZIP](https://www.python.org/downloads/release/python-31314/) | Downloaded on the cloud developer host; verified full publisher SHA-256 `90b4e5b9898b72d744650524bff92377c367f44bd5fbd09e3148656c080ad907`. Filename `python-3.13.14-embed-amd64.zip`. No Windows install. |
| [PyPI python-sox 1.5.0](https://pypi.org/project/sox/1.5.0/#files) | No published binary wheel. The official sdist SHA-256 `12c7be5bb1f548d891fe11e82c08cf5f1a1d74e225298f60082e5aeb2469ada0` matched. An offline build with Python 3.12 builder, wheel 0.48.0, setuptools 84.2.1 and `SOURCE_DATE_EPOCH=1710892800` made universal wheel SHA-256 `334a51501f6a26c97392b26e78cc28dab6b2439a9606c73bd5b94dcfae977a77`. The wrapper wheel does not include the external SoX program. Determine whether the exact ASR/CustomVoice inference routes invoke that program before exposing the package. |
| Official Qwen weights + config files | `models/qwen-speech-manifest.preview.json` contains four pinned HEAD revisions, exact file lengths/commit blob hashes, and upstream LFS weight SHA-256 pointers. The model weights themselves were not downloaded. |

## Release builder (never user setup)

Build two independent runtime wheelhouses. ASR uses `qwen-asr==0.0.6` and
`transformers==4.57.6`; TTS uses `qwen-tts==0.1.1` and
`transformers==4.57.3`. An audited lock must pin every package/version to one
exact Windows x64 CPython 3.13 compatible wheel of the selected CPU/CUDA flavor,
using declarations such as `package==version --hash=sha256:<digest>`. Lock
platform dependencies explicitly, including exact matching official Torch and
torchaudio for TTS, numpy, soundfile/native codec path, and the reproducibly
built Python SoX wheel. No direct URLs or pip options in the install lock.
Use official PyPI and the appropriate official PyTorch index during the
CI-only resolution step; record native runtime/license conditions.

From a release builder with pip (the user's app never runs pip):

```sh
python tools/stage_qwen_windows_runtime.py \
  --provider qwen-tts --device cpu \
  --python-zip python-3.13.14-embed-amd64.zip \
  --python-sha256 90b4e5b9898b72d744650524bff92377c367f44bd5fbd09e3148656c080ad907 \
  --wheelhouse reviewed-wheelhouse-tts --lock windows-x64-cpu-tts.lock \
  --destination runtime-tts
```

It verifies the Python archive, stages only hash-pinned local binary wheels,
creates isolated Python import roots, copies the reviewed worker, and emits a
deterministic per-file runtime lock before atomic promotion in the build
workspace. It never invokes the produced interpreter. The build output is
not approved until it is tested; its lock hash must not be fed to production
with a fabricated fixture or unverified dependency set.

## Gate before implementing the Packages download

- Build/test the real locked Windows ASR and TTS wheels under embedded Python
  while disconnected to catch missing dependencies, ABI mismatch, external
  program calls, path behavior and hidden downloads. The first meaningful
  tests are full package import/warm and synthetic 1.7B Italian generation
  with a verified official preset, then end-to-end current-user app Talk on a
  consented test machine. Capture load latency, first audio, real-time factor,
  interruption and peak RAM/VRAM. No Windows runtime proof exists yet.
- Pin the exact trusted runtime **manifest** SHA in the release build. Current
  Windows CPU dispatch recognizes that release-time pin
  (`SOULBOT_QWEN_TTS_RUNTIME_LOCK_SHA256` or
  `SOULBOT_QWEN_ASR_RUNTIME_LOCK_SHA256`). These are release-builder inputs,
  never user-editable configuration. The host verifies all runtime/model assets
  inside the app data tree before exposing presets, then rechecks before
  starting a worker. No runtime pin means nothing to download or activate.
- Add one explicit Packages action containing the approved runtime lock and
  model revision. Native Rust downloads into a private stage, verifies staged
  bytes/file list and then atomically promotes into
  `speech-providers/{qwen-tts,qwen-asr}/runtime/cpu`,
  `models/{quality,compact}/<revision>` and an app-owned `cache/{quality,compact}`
  under that provider root. Keep runtime shared between profiles. Do not
  implement an arbitrary URL downloader, fallback to system Python, or
  install anything on a user machine by default.

The resolver, provider transport, ready-gated desktop dispatch and release
builder are implemented. **The complete audited Windows wheel locks,
real offline hardware smoke, and end-user installer download step remain
unfinished.** Therefore the real app still does not offer Qwen as a working
download. The locked build and synthetic tooling tests prove their respective
code boundaries, not voice quality or shipping readiness.

## December 22 candidate checkpoint

The official Windows CPython 3.13 CPU wheel candidates are recorded in
`tools/locks/windows-cp313-{asr,tts}-wheel-candidates.json`. Every wheel has
an exact length and SHA-256; the local Sox wrapper wheel is separately pinned.
The release-builder-only `build_qwen_runtime_bundle.py` validates those
inputs, downloads only approved publisher HTTPS assets, creates an offline
hash-required lock and stages a deterministic runtime candidate plus notice
inventory. Stage tests include inert wheel fixtures; none run model inference.

The actual TTS set (89 wheels) was staged on the cloud, including the updated
multilingual protocol worker. Its candidate runtime manifest hash is
`ca9a6b2610b019988b6377d3ff69e3597be88c13015b82b7389ea4b7e59d2736`.
The actual full ASR set (96 wheels) also staged, but must **not** be published:
PyAV carries FFmpeg binaries linked to x264/x265 with separate redistribution
conditions. A slim ASR candidate without the unused multimedia utility and
PyAV requires fresh offline native inference proof. TTS is not affected by
that PyAV dependency, but all third-party notices and source obligations
still require review. Neither candidate is approved for release or activated.

Native package action now copies the trusted shipped runtime files under app
data on explicit package selection and obtains pinned upstream model assets
via the existing cancellable HTTPS downloader. It never uses system Python or
installs packages globally. Only reviewed and native-tested runtime manifest
pins may be supplied in a release build. Model downloads are optional and
remain outside the installer; preset voices share the same model data.

## Real inference checkpoint

- Official Qwen3-TTS 12Hz 0.6B CustomVoice with verified weights, exact
  archived worker, Linux CPU / four cloud threads: warm 8.162 s, actual
  synthesis 28.923 s for 3.52 s non-silent Italian mono PCM16 24 kHz.
  WAV SHA-256 `3f3c08a0c942ed5d910e15c6cb3f5cc1d39f0e62ca198f35144dd3508cfbe213`.
  No external SoX executable was needed in that run. **Not a real-time
  default and not a Windows or 1.7B/clone test.**
- ASR candidate without unused qwen-omni-utils and av: the official Qwen3-ASR
  0.6B model at revision `5eb144179a02acc5e5ba31e748d22b0cf3e303b0`
  was downloaded and every model file matched its pinned size/SHA-256
  (weights `79d6cbd4c98c7bbffe9db2edac07f56cd6637d0d5944b27f6c2b8353840323ea`, 1,876,091,704 bytes).
  The actual packaged Python worker ran with offline flags in an isolated Linux
  CPU environment, four threads, on a 3.84-second synthetic Italian reference
  resampled to mono PCM16/16 kHz. Cold warm: 11.359 s. Explicit Italian:
  2.978 s; automatic language: 3.367 s. Both produced exactly
  `Ciao, questa è una breve prova della voce locale.` No user recording was
  accessed. This is a smoke test, not a comparative accuracy benchmark,
  Windows acceptance, or proof of lower latency than native Whisper Turbo.
- Official llama.cpp b13171 native Qwen3-TTS 1.7B Base GGUF Q8 + Q8 mmproj:
  verified CPU Linux CLI 13.724 s for 4.08 s audio; persistent server
  first actual PCM bytes 9.517 s, total 9.522 s for 4.0 s audio. The requested
  streaming response arrived all together. The official mmproj reported
  missing reference codes and fell back to speaker-embedding-only cloning
  even with transcript. The reference audio was a synthetic preset,
  not a real person's recording. CLI WAV SHA-256
  `4dff6b22c8b26389363fde408aa6827a4f1ea1428646f4480b78e6cb5e1c9e1f`.
  Native CPU improves latency but still isn't natural real time.
- Voice Studio uses the exact official Base 1.7B model revision
  `fd4b254389122332181a7c3db7f27e918eec64e3` (4,544,228,181 bytes),
  consented 3–30s mono WAV recording/import, optional transcript, local
  private save/delete, and explicit synthetic preview. Clone protocol
  fixture tests are not a real Base/Windows smoke. The Base choice is
  independently gated on release test evidence; no claimed native clone.

### Slim ASR rebuild input

The exact 94-wheel candidate omits the unused `av` and `qwen-omni-utils` dependencies, and has been imported and smoke-tested in an independent Linux environment. The build-input file `tools/locks/windows-cp313-asr-slim-wheel-candidates.json` has SHA-256 `5dc7dc79de6704b1bed326ac2b6eaf22c0a9aac92374b956ae282b0e9c379abc`; this is not a trusted runtime inventory. Rebuild with the official CPython 3.13.14 x64 embed ZIP (size 10,964,839 bytes, SHA-256 `90b4e5b9898b72d744650524bff92377c367f44bd5fbd09e3148656c080ad907`) and `tools/vendor/sox-1.5.0-py3-none-any.whl`. An existing Python 3.12+ with pip is sufficient as the build tool; the generated runtime uses the embedded CPython 3.13, not the system Python. Use `--runtime-only` to avoid an extra archive. Native Windows import/inference and redistribution notices must pass before setting runtime manifest pins.

To qualify the actual candidate, run `tools/smoke-qwen-asr.py` with the isolated
runtime's `python.exe` and `qwen_speech_worker.py`, the verified local model,
a generated (non-identifying) mono WAV, and its known exact phrase. The helper
resamples 24 kHz to 16 kHz, uses only local files and offline environment flags,
and exercises both explicit and automatic language modes. A Linux repeat with
the helper took 11.680 s to warm, 3.190 s explicit recognition and 3.583 s
automatic; the known synthetic Italian phrase matched exactly in both.

### Native Windows compact ASR qualification progress

The full 94-wheel candidate was staged on Windows with the exact CPython embed
archive and slim metadata; candidate manifest SHA-256
`fa317419f1489bc2d9282ad272f91010b0dad2829b11466d2be070d9d5267019`.
Every one of the nine model files matched its pin (1,880,618,159 bytes combined).
An initial isolated warm failed because Windows `getpass.getuser()` was called
by TorchInductor with no username under the cleared environment. The corrected
host uses a synthetic process-local username, private JIT/cache directories,
and does not inherit the user's identity. With the corrected scratch environment
and `-I -u -B`, actual native Windows compact ASR warmed in 13.669 s, then
recognized the synthetic 3.92-second Italian phrase exactly in 2.938 s (explicit)
and 3.610 s (automatic), under concurrent build load. The manifest file remained
unchanged; its complete sealed tree must also be verified before trusting it.
The real Rust host example `qwen_asr_smoke` tests the same isolated launch path
with a mono 16 kHz WAV; it is not a substitute for installer or live capture QA.
