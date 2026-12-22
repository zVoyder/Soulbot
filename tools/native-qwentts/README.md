# Soulbot direct native Qwen TTS pilot

## Pinned sources and artifacts

- [qwentts.cpp](https://github.com/ServeurpersoCom/qwentts.cpp) at Git commit `f7e9ad57e01b2fb6a3f55785d683e09a19cc0153` (MIT). Its pinned [GGML fork](https://github.com/ServeurpersoCom/ggml) submodule at `9b044a1dabb929ba14444fab3fdff5ddebe067ee` (MIT).
- Sidecar uses vendored yyjson (MIT license in yyjson.c/header). The optional upstream test HTTP server also links cpp-httplib (MIT); our sidecar does not.
- [Upstream converted GGUFs](https://huggingface.co/Serveurperso/Qwen3-TTS-GGUF/tree/b7ee2e8c7459c3bea99da23e3d178125a7d1713c), revision `b7ee2e8c7459c3bea99da23e3d178125a7d1713c`. CustomVoice 0.6B Q4 talker 604,878,080 B SHA `b3a7e6613d80f8a703c06267fc1e94d48ce91932ab82ab6e31c50f4ca4868e1e`; compatible shared 12Hz Q4 tokenizer 254,974,752 B SHA `cf3788b4d50aaa665fb6e57c170396aae03a3555fea52d2b5d0cda902d658039`. Actual downloaded bytes both verified.
- Same provider Base 1.7B Q4 talker 1,219,245,248 B SHA `ea393ebaf2167ea23ce9fc18b093822851358a950d7075cd47ab4f6ce23e887d`; Q8 talker 2,079,448,256 B SHA `4b9a33a236908dd9435a42f7a396e38038329d053b704342a6413c08544c4fda`; Q8 tokenizer 291,150,624 B SHA `1883beeed99348fc35e23dd225e9082f93f6f8c109330a33d935baa8acdbfd94`. Base values are official repository LFS pointers only; Base weights not downloaded for this pilot. Preserve Qwen Apache-2.0 notices and conversion provenance. Do not mix llama.cpp GGUF formats.
- Retain source notices for qwentts.cpp, GGML and yyjson; audit actual packaged runtime dependencies (OpenMP/compiler/vendor redistributables) and library copy set for each production target. No official direct upstream Windows prebuilt binary verified.

## Linux actual result

Release CMake 4.5.1, GCC 14.2; CPU-only, 4 GGML inference threads; code compiled with `-DQWEN_SHARED=ON -DBUILD_SHARED_LIBS=ON -DGGML_NATIVE=OFF -DGGML_OPENMP=ON`. Build passed libqwen, qwen-tts, tts-server in workspace with two compile jobs.
- Direct C ABI fixed Italian synthetic cue and named Ryan: cold init 1.688276 s; 1,920 samples first at 0.259961 s; 9 progressive callbacks; total 5.249649 s / 3.52 s audio. Real-time factor 1.4914 (wall/audio), throughput 0.6705x realtime; ~2.17 s minimum ideal prebuffer for no starvation in this single trace, before safety margin. 169,004-byte 24 kHz mono PCM16 WAV: `f7c48cba6cc6e8f46a31abfeff8fe2858681385b0ce2f374a400b44bad44d3d6`.
- Callback returning false canceled after exactly 1 chunk (first 0.274460 s, caller returned 0.274599 s; status -5).
- Sidecar added real framing: first PCM 0.25634 s, 9 callbacks, 5.41206 s total, 3.52 s. Tests reject path and unknown fields, duplicate keys, bad JSON, invalid names, and oversized frames. Kill active child after first frame (0.2797 s) then cold restart succeeded. WAV SHA `d06d8b9658e1fe3555ef43e2b94e16ba22825ece9c064eb99aedcaa0c8227bc7`.
- Linux CPU, not native Windows or GPU performance. This first chunk is not necessarily safe initial speaker playback with zero buffer; the CPU backend sustained slower than realtime. Appropriate Windows GPU release validation: first audio, sustained audio/sec, dropped frames, dynamic buffer, underrun, clean barge-in, named CustomVoice and true Base ICL using a synthetic reference only.

## Sidecar contract and Windows build outline

Host launches the immutable, digest-verified sidecar as a child process in private app-owned scratch with fixed `custom|base`, verified talker path, verified tokenizer path, and native device `CPU|CUDA0|Vulkan0`. Never expose these launch arguments as raw renderer inputs. No websocket/HTTP server is required. Clear parent env, isolate the local child, and restrict DLL search to staged dependencies in host packaging. Output is a trusted host-side protocol, not a shell string.

Inbound: u32 little-endian payload length (1..3,000,000); strict bounded JSON with positive safe-integer request ID. Custom operation: `{"id":1,"op":"speak","text":"...","language":"italian","speaker":"ryan"}`. Clone operation: `{"id":2,"op":"clone","text":"...","language":"auto","reference_text":"...","ref_pcm16le_hex":"..."}`. Own/consented reference is locally decoded and re-sampled by the host; no path, no URL, no reusable latent import. Model path arguments are generated from trusted native package manifest. Sidecar applies 3–30 s reference bounds, 30 s output bound, and capped finite PCM checks. Base operation exists in source, not exercised with live Base weights here.

Outbound: u32le payload length, 1-byte tag, u64le request ID, payload. Tag 1 READY(id=0; JSON protocol/version/mono/PCM16LE/24k), 2 real PCM chunk, 3 DONE, 4 stable error code. Host rejects malformed/misaligned frames and stale IDs/generations, pumps stdout continuously into a bounded audio queue, and caps time and bytes. This prototype writes stdout from callback and uses process kill/restart for interrupted output; production must guarantee the audio callback cannot deadlock Qt compute (dedicated bounded drain, watchdog). Pipe reader must not block waiting for full utterance. Cancel UI audio and discard queued generation immediately; child cancellation can be refined once control IPC owns a separate reader thread (qwentts already offers cooperative callback). Explicit pre-warm only when Talk armed; CPU batching remains 1.

Windows build on isolated VS x64 toolchain from the pinned source and exact submodule. Use new build directories, not the upstream helper scripts that remove their build directory:

```
cmake -S source -B win-vulkan -G "Ninja Multi-Config" -DBUILD_SHARED_LIBS=ON -DQWEN_SHARED=ON -DGGML_NATIVE=OFF -DGGML_VULKAN=ON -DGGML_CUDA=OFF
cmake --build win-vulkan --config Release --parallel 2 --target qwen
```

Vulkan needs SDK/compiler tools on the builder (deploy only required signed redistributable backends, no SDK on user), plus user's compatible Vulkan display driver. CPU variant sets both accelerator flags off; CUDA variant explicitly selects GGML_CUDA=ON, pinned supported NVIDIA toolkit, architectures and runtime files. Link the sidecar C++17 executable and yyjson C object against qwen shared import library, colocate audited ggml backend DLL(s), include applicable license/source records, then run `dumpbin /DEPENDENTS` and isolated actual Windows clean-start and smoke. MSVC setup/actual link not performed here. Also test non-ASCII Windows install/model paths; C++ argv conversion and vendor file loading must not silently fail.

## Integrated Rust host validation

The custom voice Rust transport produced an actual validated first 24 kHz mono PCM16 WAV chunk in 0.331 s after a warm request, with 10 callbacks, 4.0 s of speech in 6.114 s and cancellation after the first callback in 0.258 s. Process reuse, stale IDs, restart and symlink rejection are covered by four tests. Desktop playback has bounded adaptive buffering without generated silence. Windows and GPU release qualification, native Base voice clone, and sustained real-time performance are not established. The native CustomVoice package is hidden unless the Windows native engine has been explicitly release-qualified; the Vulkan gate is separate. The Python Base package remains independent. Do not treat Linux results as Windows acceptance.

### Reproducible sidecar build

After building the exact upstream shared library above, configure this directory independently. This CMake entry checks the two upstream Git revisions and refuses tracked source changes, links only the matching reviewed import/shared library and yyjson, and builds the reference boundary test with assertions enabled in Release.

```
cmake -S tools/native-qwentts -B sidecar-build -DQWEN_SOURCE=C:/path/to/source -DQWEN_BUILD=C:/path/to/win-vulkan -G "Ninja Multi-Config"
cmake --build sidecar-build --config Release --parallel 2
```

Place the matching dependency DLLs next to the executable for qualification, then audit the dependency tree and licenses. Linux configuration/build/reference boundary execution passed on the pinned sources; this is not evidence of Windows runtime acceptance.
