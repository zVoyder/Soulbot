# Character language and speech recognition qualification

- Each character independently saves an explicit language or Automatic. Old
  profiles without a language retain their last local recognition preference
  until edited. Language travels with new portable character files.
- Automatic ASR uses the already-qualified Qwen3-ASR Native Q8 when available,
  with the selected language explicitly passed to the runtime. An explicit
  advanced ASR override takes precedence, including Qwen Compact or Whisper.
  Discord continues automatic language detection per speaker.
- Automatic voice selection checks language support, prioritizes installed
  qualified native Qwen voices, then the qualified Python Qwen provider and
  matching installed Piper voices. A missing compatible voice is reported
  instead of silently speaking using an incompatible monolingual model.
  Qwen TTS has ten supported languages; ASR support is broader. Preset choice
  is a default heuristic, not a proven language-by-language quality ranking.
- Advanced voice overrides and cloned voices remain available. No package is
  downloaded without the user's action.

## Italian-specific ASR candidate (not yet qualified)

LocalAI's conversational Italian fine-tune of Whisper Large v3 Turbo Q5_0:
https://huggingface.co/LocalAI-io/whisper-large-v3-turbo-it-yodas-only-ggml

- Repository revision containing the exact model:
  `b7eb022472278085369f540942171ad075a74d77`
- File: `ggml-model-q5_0.bin`, 574,041,195 bytes
- SHA-256: `3ac727c1110d7651a44cf302a5e8d41f5ee409d733d88fca80a4f225f9f4558f`
- Model card declares MIT; upstream project describes spontaneous Italian
  conversational training: https://github.com/localai-org/italian-asr
- Do not interpret upstream long-audio throughput as interactive latency or
  assume the model outperforms native Qwen; its short conversational word
  error rate on the target hardware has not been measured.

Compare the exact pinned model against the installed Qwen ASR Q8 in explicit
Italian on the same diverse public or synthetic short speech, hesitation,
names, mixed-language phrases and noise. Measure uncached transcription
accuracy, final-turn latency, and RAM/VRAM with concurrent LLM loaded. Prefer
a specific model only after meaningful improvement; keep it an optional
package and preserve Qwen for the rest of the multilingual catalogue. Do not
initiate downloads on a user's PC without authorization.

## Voice quality follow-up (user feedback on Qwen Native Fast)

The existing 0.6B native Q4 voice is fast but the user reports unnatural
Italian pronunciation. Keep it as an explicit fast option; the new language
setting passes an explicit `italian` control rather than guessing from text.
Compare native Qwen with the following before changing the automatic quality
ranking. Use the same Italian short answers, measure first audio and listen
for Italian stress, rhythm, numbers and foreign words; no user microphone
or voice recording is necessary.

- [Pocket TTS](https://github.com/kyutai-labs/pocket-tts): local CPU streaming
  and independent Italian, including `italian_24l` quality mode and preset
  Giovanni. Official original checkpoint is gated on Hugging Face, so do not
  add a mandatory login or accept conditions for the user. Investigate lawful,
  ungated official conversion/runtime support such as
  [MediaPipe Pocket TTS](https://huggingface.co/litert-community/pocket-tts)
  (Italian bundle 120 MB, CC BY 4.0, runtime's own claimed TTFA is not our
  observed Windows timing). Ensure attribution, packet cancellation and no
  automatic network fetching after install before inclusion.
- [Supertonic 3](https://huggingface.co/Supertone/supertonic-3): 99M ONNX
  multilingual TTS, Italian included, fixed voices rather than cloning.
  Original source is archived; assess maintenance and license, then local
  inference performance. Do not select by vendor benchmark alone.
- [Qwen3-TTS 1.7B CustomVoice](https://huggingface.co/Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice):
  language support, higher capacity and preset voices. Qualify against
  interactive response latency; do not make a heavyweight package mandatory.
