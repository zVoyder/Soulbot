# Third-party notices and scope of the MIT license

The root [LICENSE](LICENSE) applies to original Soulbot source and documentation
made available by the copyright holder. It does not relicense third-party code,
data, models, model weights, voice assets, icons, trademarks, or independent
engine packages. Copyright and license notices supplied by third parties
continue to apply.

## Material included in the repository

- **LinnetTTS**: upstream copyright 2026 Wiseport Ltd. trading VoxRT;
  Apache-2.0. Preserve [license](engines/linnet/LICENSE) and
  [notice](engines/linnet/NOTICE), including model/training acknowledgements
  where applicable.
- **DeepFilterNet**: where present, pinned DeepFilterNet3 source and weights
  are provided by upstream under MIT OR Apache-2.0; see the original
  licenses and reproducibility notes in engines/deepfilternet/README.md on branches that include it.
  The fetched engine and weights are independent components, not relicensed
  by Soulbot.
- **SoX Python wrapper**: the wheel under tools/vendor contains the SoX Python
  wrapper's BSD-3-Clause license in its dist-info directory; see
  [vendor notes](tools/vendor/README.md). This wheel does not include the
  native SoX binary.
- **Qwen ASR runtime supplemental notices**: retained upstream copyright and
  licenses for Cython, tokenizers, gradio_client, dyNET38 and soynlp are
  documented [here](tools/notices/qwen-asr/README.md); see the note concerning
  soynlp's upstream LGPL/GPL metadata discrepancy.
- **Discord branding**: the Discord logo under rust-desktop/web/assets is
  third-party branding, not a component licensed by the Soulbot MIT license.
  Discord and related names and marks belong to their respective owners.
  No affiliation, endorsement, or sponsorship is implied.

## External and bundled engines

Additional engines, native libraries and models fetched, staged, linked or
bundled by users or by a release build have their own terms. See the following
for exact versions and component-specific notices:

- [Engine and distribution requirements](rust-desktop/BUNDLED-ENGINES.md),
  including applicable copyleft and corresponding-source obligations for
  Piper, eSpeak NG and other packaged components.
- [Pocket TTS notices](engines/pocket-tts/NOTICE), including MIT runtime and
  separately acquired Italian model CC-BY-4.0 obligations.
- [Native Qwen TTS pilot](tools/native-qwentts/README.md), including the exact
  upstream source revisions, GGUF model provenance and native dependencies.
- Original model cards, download terms, dependency manifests, lockfiles and
  licenses shipped with each independent engine.

This is a source-code notice, not an assurance that any particular installer
or downloaded model package has passed binary-redistribution review. A binary
distributor must independently identify the exact transitive dependencies,
include their applicable attribution and license texts, provide required
corresponding source and installation/replacement information, and qualify
the exact payload and platform before release. Earlier owner-testing previews
are not public release candidates.

OpenAI, ChatGPT, Discord and other service names refer to independent services;
they are not included in, sublicensed by, or endorsed through Soulbot's MIT
license.
