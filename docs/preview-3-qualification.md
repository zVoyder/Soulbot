# Soulbot 0.1.2 — next QA candidate

Do not publish or install until the exact candidate has been built and checked.

- Responsive native desktop frame, themed title bar, animated anchored sidebar,
  Settings section, companion with no enclosing card, two call controls,
  always-visible flowing captions with manual scroll preservation.
- Separate Profile, Soul (description and core pillars), Memory; migrate a
  missing starter Souly without replacing existing identities or selection.
- Discord mini guide and protected native token entry, provided transparent logo.
- Voice detection: adaptive lower threshold, hysteresis, longer preroll, short
  utterance support, optional sensitivity, and real input meter; synthetic
  low-volume/short-speech and isolated-noise tests pass. Physical microphone
  and simultaneous Discord speech still require user acceptance.
- Distinct local synthesized start/end cues and short transition animations; optional call-sounds setting.
- Native Windows cargo check passed for earlier native code f7b7382; actual
  isolated Edge layout tests passed at six widths through 70c69cc. Repeat
  against exact final source; 56 renderer fixtures pass.
- Keep qualified CPU Qwen voice/Base and compact ASR runtime. GPU TTS failed
  natural output quality and must not be included. Production Rust Llama Vulkan smoke passed on the RX 6750 XT with
  Qwen3.5 4B (666 ms first streamed content, 737 ms completed short reply,
  ~3.2 GiB dedicated VRAM); repeat against exact final source. Existing model data must survive upgrade.
- Permanent local updater key has been generated and harmless signature
  verified. Cloudflare R2/Worker and actual signed update transition remain
  pending account access and release acceptance. Do not label unsigned local
  QA as a signed/public stable release.

Additional audio QA: 60 renderer fixtures pass, including dedicated microphone
test lease and cancel on navigation, no transcription/storage/LLM during
metering, adjustable automatic/manual level, confirmed local device noise
suppression when reported, and explicit local Italian recognition language
mapped to both Whisper and Qwen. Discord stays automatic per speaker. Automatic
prefers verified Qwen Compact over Whisper Base, with independent Whisper
fallback; installed Turbo keeps precedence. Real microphone and noisy-room
performance remain acceptance tests, not claims of Krisp-equivalent quality.

## Native multilingual ASR and low-latency voice

- Official pinned Qwen3-ASR 0.6B GGUF Q8 with matching audio projector.
  Independent production-host Vulkan and CPU tests produced the expected
  Italian transcript. Standalone Vulkan, five distinct synthetic utterances:
  Italian 406 ms (6.4 s audio), English 94 ms, German 109 ms, French 141 ms,
  Spanish 94 ms. First cold-context Italian host request was 1168 ms, so do
  not report cached repeated samples as independent latency.
- Automatic multilingual recognition remains the default. The native model
  supports 30 languages; verify any additional language before claiming it.
- Warm independent engines, CPU headroom, parallel LLM generation and TTS,
  native ASR prefetch during silence with exact audio validation. Never
  commit a speculative transcript or start LLM/Memory/actions before final audio.
- 200 ms is a target, not a measured end-to-end conversational guarantee.
  Report endpointing, transcription, first LLM content, first audio,
  and uninterrupted playback separately.
- Final Windows requalification, concurrent VRAM telemetry and installer
  verification remain pending. Only enable native ASR/ASR Vulkan compile
  gates after exact runtime verification; GPU TTS remains excluded.
