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

**Cloud Automatic** in the 0.1.13 source tries configured eligible cloud providers in priority order, then uses eligible fallback. Optional Sign in with ChatGPT is strictly limited to a signed-in user's own local desktop session and requires explicit data-processing consent. It cannot be used for Discord requests. Other API-key providers may receive only authorized context. Local speech transcription and synthesis remain separate; Discord audio travels through Discord, and processing depends on permission and speaker consent.

Provider terms, rate limits and possible charges depend on the provider and your account. The Free Models Only option does not establish a provider's billing status. Check provider terms and billing settings before enabling cloud intelligence.

## Windows preview status

The currently distributed Windows beta is 0.1.8. This repository contains the consolidated 0.1.13 source candidate, including contextual transcription, sequential provider fallback, optional desktop-only Sign in with ChatGPT and simplified Discord consent and memory commands. The 0.1.13 Windows installer is not publicly available; qualification and owner testing continue. Public download information is on the [Soulbot portal](https://zvoyder.github.io/Soulbot/).

Soulbot uses Rust and Tauri. This is preview software: hardware, model quality, latency, microphone conditions and Discord group behavior can vary. The current source candidate includes native regression coverage; live account eligibility and real-world Discord behavior still require owner testing.

Public distribution requires the exact verified installer, corresponding release metadata, integrity checks and appropriate notices. The previously distributed 0.1.8 unsigned installer remains available through the portal; the historical 0.1.0 owner-testing preview is not a public release candidate. No newer public installer is claimed until its exact artifacts are qualified. See [the release checklist](docs/release-checklist.md).

## Getting started

1. Use the current Windows x64 beta from the portal, reviewing the unsigned-installer and checksum information first.
2. Open Packages. Download one compatible language model, transcription pack and voice.
3. Choose Souly or create a companion, wait until it is ready and start Talk.

A microphone, speakers or headphones, and sufficient RAM and storage for the selected models are required. Compatible GPU acceleration is model-dependent; no single minimum configuration guarantees performance.

## Development

- Rust core, including local process fixtures: `cargo test --locked --manifest-path rust-core/Cargo.toml --all-features`.
- Rust desktop: see the [Tauri development setup](rust-desktop/README.md). Run simulated bridge checks with `node --test rust-desktop/test/*.test.cjs`.
- Use the [official Tauri Windows prerequisites](https://v2.tauri.app/start/prerequisites/#windows), including WebView2 and the Microsoft C++ Build Tools, for desktop development.
- Engine tests need licensed local assets from the [pinned catalogue](models/catalog.json) and trusted upstream binaries. Keep API keys, Discord bot tokens, personal memories and recordings out of the repository.

See [architecture and acceptance checks](docs/architecture.md), the [portal source](portal/index.html), the [Windows engine staging notes](tools/WINDOWS-CPU-ENGINES.md), and the [release checklist](docs/release-checklist.md).

## License and privacy

Soulbot's original project source is released under the [MIT License](LICENSE).
Independent engines, models, media and service marks remain subject to their
respective licenses and terms; see [third-party notices](THIRD_PARTY_NOTICES.md).
Publishing the source does not constitute a qualification of any Windows
installer or approval to redistribute unrelated model/engine binaries.

Sign in with ChatGPT is implemented in the 0.1.13 source candidate; it is not part of the current 0.1.8 public beta. The integration is for eligible users' own local desktop
sessions, using their own accounts. It is not enabled for Discord inference
or shared account use. Read [privacy and optional cloud services](PRIVACY.md)
before enabling cloud providers; each provider also has its own terms.
