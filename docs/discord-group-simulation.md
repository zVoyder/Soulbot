# Discord group voice regression gate

Before every new Discord voice candidate, run:

```sh
cargo test --locked --manifest-path rust-discord/Cargo.toml --features voice -- --nocapture
cargo test --locked --manifest-path rust-core/Cargo.toml --all-features
node --test rust-desktop/test/*.test.cjs
cd tools && python -m unittest test_qwen_speech_worker.py
```

The scripted Rust host pipeline simulates 2, 4, 8, 12, 16, 20, 32 and 64 participants with mixed and fully affirmative consent. The 65-participant case must fail closed for group context/initiative while allowing an explicit independently consenting speaker to address Soulbot. The verified membership ceiling is 64 humans (unknown membership or another bot also disables autonomous group context). This cap is not the text-context size: local hints remain at most eight names and the rolling window remains at most 16 lines (220 characters per line sent as context). A 64-person room does not send its roster or all conversations to the model. Fixtures use real segmentation, local permission tickets, bounded per-speaker queues, group scheduling, classification gates, worker dispatch and streaming block paths. ASR, model probability and TTS are deterministic mocks: the measured response counts and time to the first synthetic audio block are regression indicators, not real language model accuracy or Discord performance.

The simulation prints consenting/ignored participants, scripted case counts, expected and actual responses, false interventions, missed turns, and synthetic timing. Separate fixtures verify greetings after newcomer consent (one introduction, no duplicate), 16, 20, 32 and 64 simultaneous queued consenting speakers, direct wake/follow-up, rejection of human-human chatter, withheld initiative during cooldown, recognized interruption without self-echo, and exact consent revocation. At peak simultaneous speech, the host keeps at most 64 active local segments (bounded to 15 seconds each), 64 per-speaker codecs and 16 finalized candidates. One latest utterance per speaker; when saturated, evict the oldest waiting candidate and serve the newest completed turn preferentially above eight queued items, otherwise FIFO. Recognized direct turns bypass additional classifier/ASR work before the next queued decode. Stale candidates expire after eight seconds. Tests explicitly report intentional overflow drops and confirm a previously evicted speaker can re-enter; a 64-way simultaneous conversation is not a guarantee of 64 simultaneous replies. The transport queue is capped at 256 frames, and frames older than 500ms are discarded. Every failed assertion must block the next candidate. Test model thresholds and mocked routing do not establish how a selected live provider behaves; before distributing a Windows installer, repeat in a permitted real voice channel with consenting humans, the installed local Ollama model or configured free provider, and capture actual transport/ASR/LLM/TTS latencies.

## Literal voice controls
Explicitly address the character, or speak a literal command during a verified one-person or active same-speaker exchange. The actual command worker, not generated model text, controls the connection:

- **“Mario, scrivi in chat: Ciao a tutti”** queues only the explicitly dictated text to the authorized current chat. “Scrivi in chat” asks what to write; “scrivi quello che hai detto in chat” uses only an actually delivered authorized answer.
- **“Mario, mutati” / “Mario, smutati”** stop or restore Soulbot's own outgoing voice; its receive/transcription remains authorized and active. Host only.
- **“Mario, smetti”** stops current speech without disabling future conversation. A consenting addressed participant may request this; ordinary barge-in already yields to incoming meaningful speech.
- **“Mario, vai via”** leaves only the current Discord voice connection, disables follow and invalidates queued capture. Host only. It never leaves the server.
- No voice command can mute, kick, ban or otherwise moderate a human; quotes, negation, vague future proposals and unaddressed human conversation do not authorize actions. The native action adapter reports queued, confirmed, denied or unconfirmed status separately.

The simulated control pipeline does not send actual messages, mute a real Discord call, or disconnect external participants.
