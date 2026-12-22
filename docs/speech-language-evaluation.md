# Per-language speech engine evaluation

Goal: conversational local Windows software, not the highest leaderboard score
regardless of latency. Defaults must be supported by evidence from the exact
runtime, model, voice and device. Keep optional packages and per-character
overrides; do not make downloads automatic or claim an untested engine is
the best. Fixed language selection is preferable when the speaker is known.

## Candidate families (not yet qualified)

- **Nemo:** [Nemotron 3.5 Streaming 0.6B](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b)
  + [official NeMo-Speech.cpp](https://github.com/NVIDIA/NeMo-Speech.cpp):
  streaming cache and 80/160 ms chunks, Windows Vulkan and CPU runtime.
  19 high-accuracy locales and 13 broad-coverage locales; do not automatically
  use the eight adaptation-only locales. Chunk length is not end-to-end delay.
- **Unified:** [Nemotron-Labs Unified](https://huggingface.co/nvidia/nemotron-labs-unified-asr-0.6b):
  25 European languages, algorithmic latency from 160 ms, native backend
  compatibility pending. No requirement to download when Nemo/Qwen suffices.
- **Qwen ASR:** [Qwen3-ASR](https://huggingface.co/Qwen/Qwen3-ASR-0.6B):
  existing exact native Q8 model qualified on Radeon, 30 languages. Default
  until a new candidate proves an advantage. Keep Whisper fallback. Italian
  conversational Whisper candidate and exact pin in character-language-asr.md.
- **Pocket:** [Kyutai Pocket TTS](https://github.com/kyutai-labs/pocket-tts),
  seven language models including higher-quality 24-layer variants. Official
  model weights require access consent; evaluate the public MediaPipe bundle
  as an independent distribution path with CC BY attribution.
- **Supertonic:** [Supertonic 3](https://huggingface.co/Supertone/supertonic-3),
  lightweight multilingual fixed voices; upstream archived and OpenRAIL-M
  license. Evaluate offline only with pinned assets and no unsupported download.
- **CosyVoice:** [CosyVoice 3](https://github.com/QwenAudio/CosyVoice), optimized
  for Chinese dialects, Asian and several European languages, streaming.
  Exact native Windows support, voices and redistribution qualification pending.
- **Vox:** [VoxCPM2](https://github.com/OpenBMB/VoxCPM), Apache 2.0 weights,
  30 languages, quality and expressive voice design. Upstream links to
  [native llama.cpp-omni](https://github.com/OpenBMB/llama.cpp-omni) for Vulkan.
  Profile 2B requires hardware/streaming validation before defaulting.
- **MOSS:** [MOSS-TTS Local 1.5](https://huggingface.co/OpenMOSS-Team/MOSS-TTS-Local-Transformer-v1.5)
  31 languages, language tags, streaming; four-billion-parameter backbone
  and additional acoustic modules make it a quality option, not fast default.
- **Piper:** [Piper voice catalogue](https://huggingface.co/rhasspy/piper-voices)
  language-specific fallback, individual voice license and tested pronunciation
  required. Kokoro English and other preset voices can also be compared
  ([official catalogue](https://huggingface.co/hexgrad/Kokoro-82M/blob/main/VOICES.md)).

## Candidate routing matrix for all 30 currently selectable languages

These are *test priorities*, not a verified rank. Qwen ASR remains the known
working fallback wherever it supports the language. Voice ranking established
per preset, not merely per model family.

| Language | ASR candidate(s) | TTS candidate(s) |
|---|---|---|
| Italian it | Nemo / Italian Whisper / Qwen | Pocket Italian, Vox, CosyVoice |
| English en | Nemotron English streaming / Nemo / Qwen | Pocket English, Kokoro, Vox |
| German de | Nemo / Unified / Qwen | Pocket German, CosyVoice, Vox |
| French fr | Nemo / Unified / Qwen | Pocket French, CosyVoice, Vox |
| Spanish es | Nemo / Unified / Qwen | Pocket Spanish, CosyVoice, Vox |
| Portuguese pt | Nemo / Unified / Qwen | Pocket Portuguese, Vox |
| Russian ru | Nemo / Unified / Qwen | CosyVoice, Supertonic, Vox |
| Japanese ja | Nemo / Qwen | CosyVoice, Qwen Quality, Vox |
| Mandarin zh | Qwen / Nemo broad-coverage | CosyVoice, Qwen Quality, Vox |
| Korean ko | Nemo / Qwen | CosyVoice, Qwen Quality, Vox |
| Arabic ar | Nemo / Qwen | Supertonic, Vox |
| Hindi hi | Nemo / Qwen | Supertonic, Vox |
| Dutch nl | Nemo / Unified / Qwen | Pocket Dutch, Vox |
| Polish pl | Unified / Nemo broad-coverage / Qwen | Supertonic, Vox |
| Turkish tr | Nemo / Qwen | Supertonic, Vox |
| Swedish sv | Unified / Nemo broad-coverage / Qwen | Supertonic, Vox |
| Romanian ro | Unified / Nemo broad-coverage / Qwen | Supertonic, MOSS |
| Czech cs | Unified / Nemo broad-coverage / Qwen | Supertonic, MOSS |
| Greek el | Unified / Qwen (Nemo requires adaptation) | Supertonic, Vox |
| Cantonese yue | Qwen | CosyVoice, MOSS |
| Indonesian id | Qwen | Supertonic, Vox |
| Thai th | Qwen (Nemo requires adaptation) | Piper Thai, Vox, MOSS |
| Vietnamese vi | Nemo / Qwen | Supertonic, Vox |
| Malay ms | Qwen | Vox, MOSS |
| Danish da | Unified / Nemo broad-coverage / Qwen | Supertonic, Vox |
| Finnish fi | Unified / Nemo broad-coverage / Qwen | Supertonic, Vox |
| Filipino fil | Qwen | Vox Tagalog, MOSS Tagalog |
| Persian fa | Qwen | Piper Persian, MOSS |
| Hungarian hu | Unified / Nemo broad-coverage / Qwen | Supertonic, MOSS |
| Macedonian mk | Qwen | MOSS (quality route); no fast qualified voice yet |

For languages where no qualified compatible voice is installed, show a clear
package recommendation and keep manual overrides. Do not speak with an
incompatible default voice or pretend a language is available.

## Qualification protocol

1. Use distinct, short spoken utterances across accents, numbers, technical
   terms, hesitation, code-switching, competing noise, and interruptions.
   Prefer properly licensed public speech plus synthetic cases; do not
   access the user's recordings without explicit approval.
2. Report ASR WER/CER, p50/p95 uncached latency, accuracy under explicit
   language versus automatic. For streaming record first partial, final
   stable transcript, and pause endpointing separately.
3. Listen to the same sentences from every preset: pronunciation, prosody,
   accidental word omissions/repetition, timbre consistency, natural turn
   pacing. Record first playable PCM and sustained real-time factor.
4. Test CPU and Vulkan on the actual RX 6750 XT with concurrent LLM loaded.
   Validate cancellation, no leaked stale audio, deterministic package pins,
   licenses and offline operation. Don't silently install or promote a model.
