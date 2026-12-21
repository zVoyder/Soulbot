# Soulbot Desktop (Rust/Tauri preview)

This is the Rust tray/workspace experiment. It bundles its Talk panel directly into Tauri's WebView and does not use Electron or a frontend dev server. It does not configure Discord, install the engine executables, or migrate characters from previous prototypes. The Character Library and Models & Voices tools are part of this development shell.

To try Talk, install the local Whisper CLI, llama-server, and Piper executables. Point the variables below at trusted absolute paths. Models & Voices installs pinned model files and matching assets, not executables.

| Variable | Local file |
| --- | --- |
| `SOULBOT_WHISPER_BIN` | whisper.cpp command-line executable |
| `SOULBOT_WHISPER_MODEL` (optional if installed in Models & Voices) | Whisper GGML file |
| `SOULBOT_LLAMA_BIN` | llama-server executable |
| `SOULBOT_LLAMA_MODEL` (fallback when no catalogue model is selected) | GGUF model |
| `SOULBOT_PIPER_BIN` | Piper command-line executable |
| `SOULBOT_PIPER_MODEL` (fallback when no catalogue voice is selected) | Piper ONNX voice |
| `SOULBOT_PIPER_CONFIG` (optional) | Explicit voice JSON, if needed |
| `SOULBOT_WHISPER_LANGUAGE` (optional) | Language tag supported by whisper.cpp |
| `SOULBOT_SOUL` (optional) | Fallback system instructions when no character is active |

For a development run: `cargo run --manifest-path rust-desktop/Cargo.toml` from the repository root. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for the target system. Windows uses the WebView2 Runtime. A configured build is still a development preview; permission, microphone, output device and installer behavior require a Windows smoke test.

The microphone is off on launch. **Talk** enables capture only when a local runtime is configured; **Stop**, tray Stop, or closing the workspace disables capture and clears the local session. The tray stays available when the workspace closes; the tray's **Quit** exits completely.

**Characters** saves the name, optional surname/display override, Soul, avatar and package choices on this PC. Choose **Make active** before Talk. Selected model and voice packs must be installed, and are verified before launching inference. **Models & Voices** shows progress and supports cancellation; cancelled or invalid partial files are not treated as installed. Nothing starts the microphone automatically. Character Memory and the transcript archive are not exposed in this Rust UI yet.
