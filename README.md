# Soulbot

Soulbot is a local voice companion for Windows. Press **Talk** to speak to a character on your PC without a Discord account. Discord is an optional additional place to use the same character. Speech recognition, language models, and voice synthesis run on your PC. Discord audio still travels through Discord when you use that integration.

## Development status

**Soulbot uses Rust + Tauri.** It is a local voice assistant, not a Discord-only bot. An owner-only Windows preview is available in this repository's Releases; the next complete preview is being qualified and is not published yet. The current source implements the redesigned Talk workspace, character library with separate Soul and Memory, portable profiles, local person/alias memory, transcript archive, model packages, optional Discord integration, and Voice Studio with consent-based local cloning.

The verified cloud tests include actual offline Qwen3-ASR recognition, streamed native Qwen CustomVoice synthesis, and native Base voice conditioning and cached synthesis using a synthetic reference. The Windows Rust shell and CPU C++ sidecar compile; further native Windows audio, GPU, Discord and installer acceptance tests remain necessary. The source does not mark unqualified model/runtime packages as available to users. No public installer or production auto-update channel is claimed until release acceptance passes.
- Rust core, including local process fixtures: `cargo test --locked --manifest-path rust-core/Cargo.toml --all-features`.
- Rust desktop: see the [Tauri development setup](rust-desktop/README.md). Run simulated bridge checks with `node --test rust-desktop/test/*.test.cjs`.
- The TypeScript/Electron files in this repository are an earlier reference prototype, not the release target. Its earlier checks can be run with `npm ci` and `npm test`. They do not prove Rust feature parity.
- Current gates: real Windows local engine and GPU tests, live consent-scoped Discord voice, redistribution notices, signed updates and public release packaging.

Use the [official Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows), including WebView2 and the Microsoft C++ Build Tools, for desktop development. Engine tests need licensed local assets from the [pinned catalogue](models/catalog.json) and trusted upstream binaries. No Discord credential is needed for desktop Talk, and credentials must never be committed.

See the [architecture and acceptance checks](docs/architecture.md), the [English GitHub Pages portal draft](portal/index.html), the [Windows engine staging notes](tools/WINDOWS-CPU-ENGINES.md), and the [release checklist](docs/release-checklist.md).
