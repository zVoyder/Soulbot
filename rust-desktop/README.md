# Soulbot Desktop (Rust/Tauri preview)

This is the Rust tray/workspace experiment. It bundles its Talk panel directly into Tauri's WebView and does not use Electron or a frontend dev server. It does not configure Discord, install engines or models, or migrate characters from previous prototypes.

To try Talk, install local Whisper CLI, llama-server, and Piper and point these environment variables at trusted absolute paths before launching the app:

| Variable | Local file |
| --- | --- |
| `SOULBOT_WHISPER_BIN` | whisper.cpp command-line executable |
| `SOULBOT_WHISPER_MODEL` | Whisper GGML file |
| `SOULBOT_LLAMA_BIN` | llama-server executable |
| `SOULBOT_LLAMA_MODEL` | GGUF model |
| `SOULBOT_PIPER_BIN` | Piper command-line executable |
| `SOULBOT_PIPER_MODEL` | Piper ONNX voice |
| `SOULBOT_PIPER_CONFIG` (optional) | Explicit voice JSON, if needed |
| `SOULBOT_WHISPER_LANGUAGE` (optional) | Language tag supported by whisper.cpp |
| `SOULBOT_SOUL` (optional) | Text for the session's system instructions |

For a development run: `cargo run --manifest-path rust-desktop/Cargo.toml` from the repository root. See the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for the target system. Windows uses the WebView2 Runtime. A configured build is still a development preview; permission, microphone, output device and installer behavior require a Windows smoke test.

The microphone is off on launch. **Talk** enables capture only when a local runtime is configured; **Stop**, tray Stop, or closing the workspace disables capture and clears the local session. The tray stays available when the workspace closes; the tray's **Quit** exits completely.
