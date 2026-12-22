# Stage qualified native Qwen and ASR resources

The installer resource directory is assembled only from exact artifacts that passed native Windows qualification. Do not copy model weights, a personal recording, a character profile, or Discord credentials into the source or installer. Do not use a graphics driver or the Vulkan SDK as an app dependency. The driver installs the Vulkan loader separately; the independent CPU engine remains usable if Vulkan is unavailable.

1. Build CPU and optional Vulkan sidecars from the exact pinned qwentts/GGML commits and reviewed Soulbot bridge source. Keep separate binary trees. In both tests, validate real CustomVoice PCM and consented synthetic Base conditioning/reuse/cancellation; for Vulkan, confirm the actual discrete GPU and measure first PCM plus sustained throughput. Verify the Rust host as well as C++ IPC.
2. Record SHA-256 and exact sizes of the reviewed EXE/DLL set. Include app-local Microsoft VC/OpenMP runtime files only from the appropriate official redistributable package when redistribution rights and notices are satisfied. Do not copy them from System32. The format is:

```json
{
  "schemaVersion": 1,
  "target": "x86_64-pc-windows-msvc",
  "kind": "cpu",
  "qwenCommit": "f7e9ad57e01b2fb6a3f55785d683e09a19cc0153",
  "ggmlCommit": "9b044a1dabb929ba14444fab3fdff5ddebe067ee",
  "files": [
    {"path": "soulbot-qwentts-sidecar.exe", "bytes": 1234, "sha256": "EXACT_ARTIFACT_SHA256"}
  ]
}
```

This abbreviated schema is not a valid complete inventory: include every required DLL from the actual qualified runtime as well. Use `kind: "vulkan"` for the separate GPU build. Preserve the digest of each actual inventory.

3. Stage the verified slim ASR runtime using the pinned builder. Confirm the actual Windows compact 0.6B transcription in explicit/automatic language with `smoke-qwen-asr.py`. Capture the exact runtime manifest SHA independently. Do not enable the 1.7B or Python TTS profiles unless qualified separately.
4. Run `stage-qualified-windows-voice.py` with the reviewed native source directories, manifest paths/pins, ASR directory/pin, and a fresh staging directory. Optional Vulkan inputs require all three flags. This copies only hash-verified files, retains independent engine paths, and does not publish or install anything. Add the independently verified Whisper/llama/Piper trees and the audited source/license notices to `provisioned/notices/` (mapped to installed `notices/`). Preserve the GPL Piper corresponding-source archive as a separate exact distribution asset, not the private Soulbot repository. For those dependencies, see the Windows CPU staging notes.
5. In the exact installer build, use `tauri.qualified-speech.conf.json` only if both resource trees are ready. Set `SOULBOT_NATIVE_QWENTTS_TESTED=1`, `SOULBOT_NATIVE_QWENTTS_BASE_TESTED=1`, and Vulkan gates only for the corresponding tested runtime, plus the compact ASR runtime lock and profile gate when it passes. A build flag is not an inference test, and no gate may be set to make missing tests disappear.

A successful staging helper does not establish a release. Verify the clean installer, live Talk/Discord consent and audio behavior, signed updater transition, and public artifacts before calling the release complete.
