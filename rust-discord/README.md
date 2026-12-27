# Soulbot Discord gateway

Optional Serenity adapters for official Discord **bot** accounts. The default build makes no connection. To integrate the adapter, build with `gateway` for text or `voice` for text plus voice. The host passes a local `ReplyEngine`, starts the returned Serenity client, and owns its graceful shutdown. The Windows desktop shell uses the discovery-based voice gateway.

## Text

The gateway listens for direct mentions and registers `/ask` in guilds where the local application bot is actually installed. Responses stay in the original channel or thread and never trigger mentions. No privileged Message Content intent is requested. Owner-directed cross-channel message delivery is a separate capability and is not exposed here.

## Voice

The desktop uses `build_discovered_client` to discover the actual installed guilds and permitted rooms. Legacy library callers can still opt into an explicit allowlist through `build_client_with_voice`. The host can use `/join`, `/leave` or `/follow`; follow only operates within the server where enabled. If the owner leaves the call, audio consent immediately expires. Soulbot will not join rooms that do not allow it to announce itself in the room's text chat. Only use ordinary voice channels where Soulbot can View, Connect, Speak and Send Messages. Transport, codec, and DAVE support are delegated to [Songbird](https://github.com/serenity-rs/songbird/releases) 0.6.1.

### Consent and transport

Each previously unknown participant receives a single targeted consent prompt in the current voice channel's text chat when Soulbot joins or the participant joins. The buttons are bound to that participant and the current session; confirmation is ephemeral. Alternatively, `/consent` grants the disclosed local transcription, local conversation/voice transcript archive, and configured cloud text uses for that account in the server. `/consent off` stops processing, while `/consent erase` also erases that account's server-scoped voice transcripts. Existing narrower saved grants never silently gain cloud authorization. Declined/revoked accounts are not prompted again. A participant who does not consent is ignored; their voice does not prevent other consenting participants from interacting.

Songbird decrypts the Discord transport; the gateway verifies the individual speaker, room, and current consent generation before creating or using a local Opus decoder or exposing PCM. Neither raw audio nor nonconsenting speech is sent to ASR, memory or an LLM. Transport metadata is still necessary to identify the sender. The per-speaker PCM receiver remains active during output. Codec state is scoped to the speaker/session consent generation; duplicate/late sequence numbers are discarded. This selective receive path requires genuine Discord/DAVE acceptance testing.

### Responsive group conversation

Explicit character names (including tightly bounded transcription typos) and recent reciprocal questions from the same participant bypass an extra classifier. Verified consenting participants have a speaker-attributed rolling dialogue window. An ambiguous utterance can be assessed with a strict numeric 0–1 score: this is a heuristic appropriateness score, not calibrated confidence. Higher scores are required for spontaneous initiative, which is rate-limited; irrelevant chatter should not provoke a reply. The selected cloud router can be used if the text payload consists entirely of participants who explicitly granted cloud consent; otherwise inference stays local. A direct, explicitly addressed consenting speaker does not need to wait for unrelated speakers to be silent. ASR scheduling keeps one outstanding finalized utterance per speaker and processes a single group utterance at a time to avoid blocking addressed requests behind a whole batch. The output pipeline streams model phrases to speech synthesis and checks authorization before every block; meaningful incoming speech can cancel stale output without discarding the newly arriving segment.

The desktop's local Ollama integration discovers already installed local models at 127.0.0.1:11434 and presents them in Packages. Install and start Ollama separately and add a local model; refresh Packages and select that model for the character. Soulbot never automatically downloads or enables paid/cloud Ollama models. The official selected cloud settings remain separate.


Recognition during the host session uses a bounded account-based first-contact marker only after a real addressed interaction. To optionally recognize the same account across servers and host restarts, the speaker must first enable their portable personal `/memory` and explicitly choose `/voice-familiarity remember`. A later, actually addressed conversation records only the boolean previous-contact marker, under that character and authenticated Discord account, in protected local SQLite. No aliases, private notes, rooms, transcript, source audio, timestamps, or biometric identities are stored by that marker. The optional marker is not exported with characters. The next live voice opt-in permits a generic welcome-back greeting under the same quiet-room constraints. `/voice-familiarity forget` erases the marker without changing private notes; disabling portable personal Memory also erases it and invalidates stale writes. Turning off live voice consent stops live greetings and forgets the session marker, without deleting separately approved private memory or durable preference. A host without the durable memory adapter retains only transient recognition.

These behaviors have deterministic policy/fixture tests. Real multi-user Discord voice and Windows installation acceptance still need a configured bot and consenting participants.

## Configuration and verification

Desktop: select **Invite to Server**. On the first use, create your personal Discord application in the official Developer Portal and copy its bot token into the Windows Security dialog. Soulbot verifies that it is a personal application bot (not a user token or team app) and opens the [official guild authorization endpoint](https://docs.discord.com/developers/topics/oauth2). Choose the server and authorize the requested View Channel, Send Messages (including threads), Read Message History, Connect and Speak permissions. No Administrator permission, account password, per-server ID, voice-room ID or user OAuth access token is needed. The bot must have the applicable permissions granted in Discord itself. If the application requires a code grant, disable that setting before retrying. Choose Invite again to add the bot to another guild; Stop in the tray disconnects the local host.

Legacy library callers can supply an explicit owner/guild/channel scope and local secret manager. Never paste a token into chat or put it in source. Neither tests nor compile checks need a token.

- `cargo test --locked --features gateway` tests the text integration boundary.
- `cargo test --locked --features voice` also tests consent and frame invalidation. The bundled Opus dependency needs CMake and a native C/C++ toolchain.
- Live multi-guild gateway behavior, voice connection, end-to-end speech and Windows installation are not verified.
