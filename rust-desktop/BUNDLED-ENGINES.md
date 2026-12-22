# Windows x64 engine resources

This is the release resource contract, not a published installer. Tauri native Talk and Discord resolve their packaged engine paths through this resolver; an installed-build verification is still required. It never searches PATH, working directories, downloads, user profiles, or webview input for executables.

Read [the pinned engine staging notes](../tools/WINDOWS-CPU-ENGINES.md) and [the resource manifest](../tools/windows-engine-layout.json). The two ggml distributions have separate DLLs and must never be merged. Build the Piper native executable from its pinned official source, not a Python wheel renamed as an executable. Preserve each complete engine directory, including transitive dependencies. Move its verified executable directory as a unit into the canonical directory in the manifest, not just its EXE.

## Release-only bundle layout

Keep the base Tauri configuration suitable for unsigned development; do not make a clone need binaries. After approved runtime artifacts are staged into provisioned/engines/ beside Cargo.toml, apply the checked-in tauri.bundled-engines.conf.json overlay using the Tauri CLI build --config option. It uses this [Tauri resources map](https://v2.tauri.app/develop/resources/):

    {
      "bundle": {
        "resources": {
          "provisioned/engines/": "engines/"
        }
      }
    }

The installer must include the complete staged engine trees. SHA-256-pin the reviewed input archives and record hashes for the produced portable build inventory. Collect the applicable engine and transitive library notices before bundling. For Piper, arrange the applicable GPL corresponding-source offer or accompanying source, including the exact built source and build scripts, eSpeak NG and phoneme data notices, ONNX Runtime notices, and any dependencies requiring attribution. Source and notices must correspond to the runtime actually delivered; subprocess use does not remove redistribution obligations. Review separately before shipping and do not assume public hosting supplies Authenticode or license compliance.

## Native setup wiring

Take app.path().resource_dir() from the Tauri app and call EnginePaths::from_resources(&dir) lazily when preparing Talk or Discord. Pass its exact canonical paths to the existing native process adapter. Use no user-controlled directory in release, including a fallback. Only debug builds with SOULBOT_ALLOW_DEV_OVERRIDES=1 honor SOULBOT_*_BIN, model overrides, or development-only text settings. For an unstaged debug workspace specify all three binary overrides; partial debug overrides need the remaining bundled engine paths. Fail closed if official bundled contents are missing or unsafe. The Windows release process adapter clears inherited PATH and loader variables and uses the explicit executable, sibling DLLs, private scratch TEMP/TMP, and Windows system directory obtained from Win32. Never make the model directory an executable search directory.

Windows reparse points, traversal, missing binaries and wrong PE header shape fail the provided layout check. The trusted installer and OS permissions are the trust boundary: PE structure is not an authenticity signal, it does not prevent post-install tampering by a user who can modify the app installation, and runtime checks do not replace the packaging digest inventory and installer verification. This intentionally does not copy files to a writable model location.

Select installed STT and TTS packages from the checksum-verified model catalogue when no profile selection has been configured, and keep the existing Fast/Deep routing for installed local LLMs. If none are available, direct the user to Models. Models/voices are still opt-in downloads and stay in the model directory, not the installer or executable directory. No API billing, Python installation or SOULBOT_* setup is part of the end-user release flow.

## Verification boundary

The previously reported Windows native engine smoke covered Whisper/llama from their pinned archives and the pinned source-built Piper; Piper returned float32 WAV with Paola and Soulbot's PCM normalization protects playback. Such staging is not the final installer. The standalone resolver tests build filesystem fixtures and test path/PE checks without running a binary; the Windows-specific reparse checks also compile for the MSVC target. Before enabling the release overlay, verify the staging inventory, bundled resolver on a fresh installed Windows x64 app, and real model-backed transcription, chat, and voice without any engine or model environment variables. Test unsupported CPU/system-runtime behavior and uninstall/reinstall without deleting user models or profiles unless requested. Keep the download unpublished until those gates and dependency licensing checks pass.

## Native Qwen engines and optional accelerator

Stage two separate source-qualified directories: `engines/qwentts` (CPU-only)
and `engines/qwentts-vulkan` (Vulkan plus CPU support, optional). Do not combine
DLL trees. Both use `soulbot-qwentts-sidecar.exe` and their own matching qwen,
ggml, ggml-base and ggml-cpu DLLs; the Vulkan directory additionally requires
its matching GGML Vulkan backend where built as a DLL. Collect only reviewed
transitive app-local redistributables, corresponding source notices and build
provenance. Do not copy the graphics driver or install a Vulkan SDK on the end
user's system. The native CPU runtime is independent, so failure to load the
Vulkan runtime or driver cannot break CPU Talk.

The accelerated child uses qwentts' `auto` backend mode; the pinned GGML
`ggml_backend_init_best()` chooses a discrete GPU first, then an integrated GPU,
then CPU. Only expose accelerators after real Windows GPU inference and
cancellation tests; do not assume `Vulkan0` is a discrete card. A failed
accelerated request may retry on CPU only before any PCM has been delivered.
The separately gated Native Base package uses the same isolated structure.

When the CPU ASR runtime has passed offline inference on native Windows, stage
its audited manifest and complete isolated runtime under
`provisioned/qwen/qwen-asr/cpu/` and use `tauri.qualified-speech.conf.json`
instead of the engine-only overlay. Record the exact runtime manifest SHA-256
in `SOULBOT_QWEN_ASR_RUNTIME_LOCK_SHA256`. Also set explicit tested-profile
compile gates, such as `SOULBOT_QWEN_ASR_COMPACT_TESTED=1` **only** after a real
0.6B native Windows model test. The 1.7B ASR and Python CustomVoice variants
remain hidden unless independently qualified using their profile-specific gates.
Voice is warmed before the GPU-fit LLM so llama-server's memory fitting sees
the persistent voice reservation; CPU models remain the fallback.
