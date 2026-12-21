# Soulbot

Soulbot is a local voice companion for Windows. Press **Talk** to speak to a character on your PC without a Discord account. Discord is an optional additional place to use the same character. Speech recognition, language models, and voice synthesis run on your PC. Discord audio still travels through Discord when you use that integration.

## Development status

**The first release is now targeting Rust + Tauri.** The Rust core owns cancellable local voice turns, audio validation, and session boundaries. The Tauri desktop shell is wired to local Whisper, llama-server and Piper. The Rust suite and simulated WebView bridge pass, and the shell passes a Windows MSVC-target code check. The desktop Character Library persists the selected character, Soul and avatar locally, and Models & Voices supports verified downloads of bundled catalogue data. Selected installed character models and voices are used by desktop Talk. A temporary development check downloaded the pinned Italian Paola pack over HTTPS and independently reverified all three files. Desktop Talk includes an opt-in, searchable local history of final captions. The optional Discord crate provides separately tested text and voice transports with consent and route boundaries; it is not connected to the desktop release yet. The app still needs physical Windows audio, release packaging, live Discord, and update verification. No Windows release is available.

- Rust core, including local process fixtures: `cargo test --locked --manifest-path rust-core/Cargo.toml --all-features`.
- Rust desktop: see the [Tauri development setup](rust-desktop/README.md). Run simulated bridge checks with `node --test rust-desktop/test/*.test.cjs`.
- The TypeScript/Electron files in this repository are an earlier reference prototype, not the release target. Its earlier checks can be run with `npm ci` and `npm test`. They do not prove Rust feature parity.
- Current gates: physical Windows audio with the real local engines, consent-scoped Memory parity, approved Discord voice integration, and the signed update path.

Use the [official Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows), including WebView2 and the Microsoft C++ Build Tools, for desktop development. Engine tests need licensed local assets from the [pinned catalogue](models/catalog.json) and trusted upstream binaries. No Discord credential is needed for desktop Talk, and credentials must never be committed.

See the [architecture and acceptance checks](docs/architecture.md), the [English GitHub Pages portal draft](portal/index.html), the [Windows engine staging notes](tools/WINDOWS-CPU-ENGINES.md), and the [release checklist](docs/release-checklist.md).
