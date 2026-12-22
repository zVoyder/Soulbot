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
  natural output quality and must not be included. Llama Vulkan CLI tested
  successfully, but production Rust server qualification pending; include only
  if independently verified. Existing model data must survive upgrade.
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
