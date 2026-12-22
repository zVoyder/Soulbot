# Soulbot Discord gateway

Optional Serenity adapters for official Discord **bot** accounts. The default build makes no connection. To integrate the adapter, build with `gateway` for text or `voice` for text plus voice. The host passes a local `ReplyEngine`, starts the returned Serenity client, and owns its graceful shutdown. The Windows desktop shell uses the discovery-based voice gateway.

## Text

The gateway listens for direct mentions and registers `/ask` in guilds where the local application bot is actually installed. Responses stay in the original channel or thread and never trigger mentions. No privileged Message Content intent is requested. Owner-directed cross-channel message delivery is a separate capability and is not exposed here.

## Voice

The desktop uses `build_discovered_client` to discover the actual installed guilds and permitted rooms. Legacy library callers can still opt into an explicit allowlist through `build_client_with_voice`. The host can use `/join`, `/leave` or `/follow`; follow only operates within the server where enabled. If the owner leaves the call, audio consent immediately expires. Soulbot will not join rooms that do not allow it to announce itself in the room's text chat. Only use ordinary voice channels where Soulbot can View, Connect, Speak and Send Messages. Transport, codec, and DAVE support are delegated to [Songbird](https://github.com/serenity-rs/songbird/releases) 0.6.1.

Each speaker must use `/voice-consent` from the active call before Soulbot hands audio to the host application. The default is off. Live transcription and archival are distinct choices; a new session does not inherit them. The bounded receiver yields identified, interleaved stereo PCM16 frames at 48 kHz. The host must recheck `VoiceFrame::consent_now` before using queued audio and again before committing any transcript. No raw audio is stored by this crate. `turn_bridge::run` connects this stream to any local Rust `TalkRuntime` (speech recognition, language model, and synthesis). It scopes short follow-up history to the same route and speaker, treats explicit character names as wake words, stops playback and cancels work on audible interruption, and exposes consent-scoped transcript callbacks. Its energy/silence gate is not a trained voice activity detector. The desktop host must start the bridge and supply its runtime, character, and archival UI; the crate does not save transcripts itself. The audio adapter accepts validated PCM WAV synthesis and prepares a local Songbird source without an external media process.

## Configuration and verification

Desktop: select **Invite to Server**. On the first use, create your personal Discord application in the official Developer Portal and copy its bot token into the Windows Security dialog. Soulbot verifies that it is a personal application bot (not a user token or team app) and opens the [official guild authorization endpoint](https://docs.discord.com/developers/topics/oauth2). Choose the server and authorize the requested View Channel, Send Messages (including threads), Read Message History, Connect and Speak permissions. No Administrator permission, account password, per-server ID, voice-room ID or user OAuth access token is needed. The bot must have the applicable permissions granted in Discord itself. If the application requires a code grant, disable that setting before retrying. Choose Invite again to add the bot to another guild; Stop in the tray disconnects the local host.

Legacy library callers can supply an explicit owner/guild/channel scope and local secret manager. Never paste a token into chat or put it in source. Neither tests nor compile checks need a token.

- `cargo test --locked --features gateway` tests the text integration boundary.
- `cargo test --locked --features voice` also tests consent and frame invalidation. The bundled Opus dependency needs CMake and a native C/C++ toolchain.
- Live multi-guild gateway behavior, voice connection, end-to-end speech and Windows installation are not verified.
