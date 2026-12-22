# Soulbot 0.1.1 — Preview 2 qualification record

**Internal candidate, not an uploaded release.** This version is reserved for the next complete owner-only test build. An internal version number does not grant release acceptance. Do not publish until the requested features are present and the corresponding tests and distribution decisions are complete.

## Included source changes

- Souly identity, compact/expanded character navigation, animated Talk presence, live interim/final transcript and searchable history, settings and session status.
- Character Soul and Memory portals, portable character data, person-level aliases and structured memory; separate scope for Discord account identity and consent. No voice biometric identity matching is advertised until independently supported.
- Local Packages catalogue, checksum-pinned LLM/Whisper and optional qualified Qwen packages. Fast/deep local model routing; CPU and possible Vulkan LLM paths remain separate.
- Native Qwen CustomVoice 0.6B Q4 preset speech, genuine streamed PCM; native Qwen Base 1.7B Q4 consented reference cloning, private in-memory conditioning, restart and interruption handling. Official Python Qwen quality profiles that were not independently qualified remain unavailable.
- Qwen3-ASR 0.6B CPU isolated runtime and private Torch cache; no global Python installation. The existing Whisper Turbo/quality choices remain selectable. The 1.7B Qwen ASR profile is not exposed without its own native acceptance.
- Discord official personal bot setup, server discovery, consent, attributable speech, addressed/reciprocal conversation policy, progressive bounded PCM playback and interruption. Live Discord connection and multi-person acceptance are still required.

## Measured native Windows results

These are single synthetic cue measurements on the test PC, not an end-to-end voice latency promise. No user's microphone or reference voice was captured during engine tests.

| Path | Observed result |
| --- | --- |
| CPU Qwen CustomVoice | 125 ms to first generated PCM, 5.04 s of speech in 4.578 s on one run; 3.92 s in 4.33 s under concurrent load. |
| CPU Qwen Base cached voice | actual Rust host warm/prepare 1.422 s; first PCM 2.224 s on first reply and 0.343 s on second; still slower than real-time sustained audio under these conditions. Cancel/reprepare verified. |
| Qwen3-ASR compact | actual Rust host warm 12.993 s, explicit Italian 3.010 s, automatic language 3.184 s for a synthetic phrase. Both recognized the exact normalized text. Full sealed runtime inventory passed: 29,834 files; manifest SHA-256 `fa317419f1489bc2d9282ad272f91010b0dad2829b11466d2be070d9d5267019`. |
| Radeon RX 6750 XT Vulkan TTS | Binary compiles, but output is not quality-qualified: short input repeatedly produced 28.8 seconds and peak clipping, including no-flash-attention/clamp/FP16/cooperative-matrix safety experiments. Do not stage or enable GPU TTS for this release. CPU speech fallback is independently qualified. |
| Vulkan LLM | Optional; must verify offload and valid response on a known pinned model before staging. |

## Remaining acceptance

1. Qualify the exact complete Windows installer and app startup, on an authorized isolated install or owner-directed upgrade. Confirm no loss of existing models/profiles. Use the user's microphone only after an explicit interactive start.
2. Owner enters their personal Discord bot token in the protected native setup, never in chat or source. Select an authorized test server and voice room with consenting participants. Verify actual join, speech in/out, barge-in, mentions, follow/leave, and memory scopes without leaking secrets or unrelated conversations.
3. Sign update artifacts, test the exact signed update transition and idle/active gating; publish through the existing Cloudflare account (Pages portal, R2/Worker if available) only after release acceptance; no additional repository. Keep development source private. If any gate is not met, say which rather than inventing a verified release.
4. Review the dependency notices and source obligations for each staged engine/runtime. Do not ship model weights or personal data in the installer.
