# Soulbot

**A local-first AI voice companion for Windows.**

Soulbot lets you create companions with distinct personalities, voices and memories, then talk to them on your PC. Desktop Talk does not require Discord. An optional Discord integration brings a companion into permitted voice channels.

## What you can do

- Talk through your microphone, follow live captions and switch between companions.
- Customize a companion's **Soul**, language, appearance and voice; keep its memory separate from other companions.
- Download compatible local language models, speech recognition and voice packages on demand. Supported models can use compatible CPU or GPU acceleration.
- Use memory documents and conversation summaries for continuity; review, clear or export supported companion data.
- Choose preset voices or create a local reference-based voice in Voice Studio using a compatible cloning model and a recording you have permission to use.
- Host an optional Discord bot in authorized channels with account-scoped consent, speech recognition, captions, and supported explicitly requested text actions.

## Local and optional cloud intelligence

**Local Only** is the default: downloaded AI, speech recognition and voice synthesis models run on compatible hardware. No cloud AI account or key is required. Internet access is needed to obtain installation and model packages.

**Cloud Automatic** uses supported providers that you configure with your own API keys. Eligible text generation requests can send conversation text, relevant memories and companion context to enabled providers, with local fallback. Speech recognition and voice synthesis run locally. Discord group intelligence remains local; Discord audio travels through Discord, and transcription and storage depend on permissions and speaker consent.

Provider terms, rate limits and possible charges depend on the provider and your account. The Free Models Only option does not establish a provider's billing status. Check provider terms and billing settings before enabling cloud intelligence.

## Windows preview status

The approved 0.1.8 QA implementation is tracked on the private `fix/ai-provider-settings` branch; `main` remains the earlier development baseline until release qualification is complete. Public release information is on the [Soulbot portal](https://zvoyder.github.io/Soulbot/).

**0.1.8** uses Rust and Tauri. The preview has undergone Windows and synthetic voice/Discord testing, but remains preview software: hardware, model quality, latency, microphone conditions and Discord group behavior can vary.

Public distribution requires the exact verified installer, corresponding release metadata, integrity checks and appropriate notices. No public download is claimed here until those artifacts are verified and published. See [the release checklist](docs/release-checklist.md).

## Getting started

1. Install the verified Windows x64 package when available.
2. Open Packages. Download one compatible language model, transcription pack and voice.
3. Choose Souly or create a companion, wait until it is ready and start Talk.

A microphone, speakers or headphones, and sufficient RAM and storage for the selected models are required. Compatible GPU acceleration is model-dependent; no single minimum configuration guarantees performance.

## Development

- Rust core, including local process fixtures: `cargo test --locked --manifest-path rust-core/Cargo.toml --all-features`.
- Rust desktop: see the [Tauri development setup](rust-desktop/README.md). Run simulated bridge checks with `node --test rust-desktop/test/*.test.cjs`.
- Use the [official Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows), including WebView2 and the Microsoft C++ Build Tools, for desktop development.
- Engine tests need licensed local assets from the [pinned catalogue](models/catalog.json) and trusted upstream binaries. Keep API keys, Discord bot tokens, personal memories and recordings out of the repository.

See [architecture and acceptance checks](docs/architecture.md), the [portal source](portal/index.html), the [Windows engine staging notes](tools/WINDOWS-CPU-ENGINES.md), and the [release checklist](docs/release-checklist.md).
