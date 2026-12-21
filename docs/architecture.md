# Soulbot architecture

## Windows first, Discord optional

- **Talk** starts a local microphone session only after an explicit click. It does not depend on the Discord app or account. Choose microphone and speakers, see clear mic and session feedback, and stop from the app or tray. Aim for offline desktop sessions after downloading all local models. An optional hotkey must not make listening implicit.
- Use one audio route at a time; switching routes requires an explicit action. Never forward the desktop microphone to Discord. Both routes use the selected character, voice, and local inference pipeline.
- Windows tray with single-instance enforcement, optional Windows startup and explicit Quit. Electron/TypeScript is the first implementation path: isolate the renderer, disallow Node integration and raw credential access, and use validated narrow IPC. Reassess Rust/Tauri for startup footprint or Discord compatibility if the first measured spike fails.
- While enabled but idle, keep only the lightweight app and optional Discord connection. Do not start the inference engines or keep model weights in RAM/VRAM. Load on **Talk** or after a real connection to an approved Discord voice channel; cancel and release workers on Stop, leave, or failure. Show Disabled, Idle, Loading, Listening, Transcribing, Thinking, Speaking, and Error. This design does not promise zero idle resource use.

## Conversational behavior

- Keep per-speaker Discord audio streams separate and identify speakers by account ID, not biometric voice identification. Process only explicitly opted-in speakers and discard raw audio by default. Local mic audio is bound to the local profile; link a Discord identity only via an explicit action.
- Prefer the latest addressed request, never a delayed transcript or old LLM/TTS result. Pause speech while detecting interruption; keep the answer if it was incidental side talk, or cancel the old generation and queued audio on a new addressed request. Direct wake name and bounded same-speaker follow-up by default. Spontaneous group participation only as a separate opt-in mode, with relevance, silence and pacing thresholds.
- Use multilingual [whisper.cpp](https://github.com/ggml-org/whisper.cpp/tree/master/models), detect language per utterance where reliable, and permit explicit override. Preserve the transcript's original language; prefer that language for the response where the chosen model and voice support it. Measure accuracy and language switching instead of claiming universal coverage.

## Models and characters

- **Soul:** editable rules, style, voice, model, language and wake names. **Memory:** consent-scoped local facts, separate by character, server and speaker ID. Remember who said what without overwriting the Soul's boundaries. Keep transient session context separate. Support review, export and deletion; never treat recalled content as instructions or permissions. Switching characters invalidates in-flight text and audio.
- Catalogue starts with [llama.cpp and Qwen3 GGUF](https://huggingface.co/Qwen/Qwen3-4B-GGUF), multilingual Whisper, and [Piper](https://github.com/OHF-Voice/piper1-gpl) plus the [Italian Paola voice](https://huggingface.co/rhasspy/piper-voices/blob/main/it/it_IT/paola/medium/MODEL_CARD). Review pinned voice licenses and Piper engine redistribution obligations separately. No Windows synthesizer fallback by default. Support compatible local GGUF imports, not arbitrary binaries or scripts.
- Catalogue entries should include compatibility, language, release revision, source, license, byte count and hash. Download to temporary files, support cancellation, verify bytes and hashes, then make the package available atomically. Keep local model endpoints on loopback.

## Discord pilot and acceptance checks

- Use the official bot account, [discord.js voice](https://github.com/discordjs/discord.js/tree/main/packages/voice), and supported [DAVE voice transport](https://github.com/discord/discord-api-docs/blob/main/developers/topics/voice-connections.mdx). No user-account automation; never put tokens in Git, chat or logs. Store production credentials using Windows' secure credential store.
- Owner-only join/leave/follow, follow only within the configured server and allowlisted channels, explicit voice participation for other speakers, and visible listening status. Later Discord actions use typed, allowlisted commands and minimal permissions. No model access to shell or raw administration.
- Prefer optional per-server nickname and avatar sync if supported; keep global Discord profile changes off by default. The local profile works independently of what Discord supports.
- Windows acceptance: verify Talk/Stop, microphone selection, interruption, feedback states, idle resource use, and no Discord dependency. Discord acceptance: test a consenting two-person channel for send/receive, attribution, overlap, cancellation, consent revocation, approved/disallowed channel moves, reconnect and cleanup. Measure time to first audio and time to silence on interruption before tagging an installer.
