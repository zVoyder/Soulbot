# Soulbot Desktop (Rust/Tauri preview)

Soulbot Desktop is a Rust/Tauri tray app. It has no Electron dependency or frontend development server. The Windows build uses WebView2.

## Packaged Windows build

The release installer loads Whisper CLI, llama-server and Piper from its bundled private resource tree. No environment variables or Python setup are needed. In **Models & Voices**, install a transcription pack, a model that fits your RAM, and a voice pack; Talk automatically uses installed defaults unless you set a character preference. See [the bundled-engine release layout](BUNDLED-ENGINES.md). These instructions describe the intended packaged build, not a published installer.

## Developer overrides

For an unstaged debug workspace, set SOULBOT_ALLOW_DEV_OVERRIDES=1 and point the three binary variables below to the reviewed local runtime packages. Optional model and text overrides also require this flag. Release builds ignore all these variables. Models & Voices installs pinned model files and matching assets, not executables.

| Variable | Local file |
| --- | --- |
| `SOULBOT_WHISPER_BIN` | whisper.cpp command-line executable |
| `SOULBOT_WHISPER_MODEL` (optional if installed in Models & Voices) | Whisper GGML file |
| `SOULBOT_LLAMA_BIN` | llama-server executable |
| `SOULBOT_LLAMA_MODEL` (fallback when no catalogue model is selected) | GGUF model; debug fallback only |
| `SOULBOT_PIPER_BIN` | Piper command-line executable |
| `SOULBOT_PIPER_MODEL` (fallback when no catalogue voice is selected) | Piper ONNX voice; debug fallback when no profile voice is selected |
| `SOULBOT_PIPER_CONFIG` (optional) | Explicit voice JSON, if needed |
| `SOULBOT_WHISPER_LANGUAGE` (optional) | Language tag supported by whisper.cpp |
| `SOULBOT_SOUL` (optional) | Fallback system instructions when no character is active |

For a development run: `cargo run --manifest-path rust-desktop/Cargo.toml` from the repository root. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for the target system. Windows uses the WebView2 Runtime. A configured build is still a development preview; permission, microphone, output device and installer behavior require a Windows smoke test.

The microphone is off on launch. **Talk** enables capture only when a local runtime is configured; **Stop**, tray Stop, or closing the workspace disables capture and clears the local session. The tray stays available when the workspace closes; the tray's **Quit** exits completely.

**Characters** saves the name, optional surname/display override, Soul, avatar and package choices on this PC. Choose **Make active** before Talk. Selected model and voice packs must be installed, and are verified before launching inference. **Models & Voices** shows progress and supports cancellation; cancelled or invalid partial files are not treated as installed. Nothing starts the microphone automatically. The History tab, when enabled separately, stores only final captions locally. It does not store audio.
