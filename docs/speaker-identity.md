# Optional local speaker recognition

Status: not implemented or validated. Discord sender attribution already uses
the immutable account ID. The local desktop currently treats an explicitly
started private Talk session as the local owner. It must not pretend that
this proves the identity of every person near the microphone.

For an optional local-only voice enrollment, evaluate the official
[sherpa-onnx Rust speaker embedding API](https://k2-fsa.github.io/sherpa/onnx/rust-api/examples/speaker_embedding_extractor.html)
with a pinned, independently licensed CPU-ready model. It supplies
speaker embeddings, enrollment and similarity, not a proof of identity.
Choose a model only after measuring accuracy with real consenting speakers,
background noise, Italian and multilingual speech.

- Explicitly enable enrollment; each person records their own sample and
  confirms storage. Store the minimum local embedding, not raw recordings.
- Never identify a non-enrolled stranger or use voice similarities as an
  account login, permission check, or identity proof. A low-confidence,
  ambiguous, or overlapping voice is unknown; do not attach its facts.
- Keep selected speaker/profile binding separate from aliases and Discord
  accounts. An owner may link identities explicitly; do not infer links from
  names or a match score.
- Do not persist or export embeddings with a character or share them with
  other devices. Provide deletion and re-enrollment; ordinary local use
  must remain available without this feature.
- Verify cancellation, model checksum and local-only inference, false accepts
  and false rejects, latency under concurrent ASR/TTS, and person-memory
  separation before advertising voice recognition in a release.
