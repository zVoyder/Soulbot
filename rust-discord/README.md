# Soulbot Discord gateway

Optional Serenity adapters for official Discord **bot** accounts. The default build makes no connection. To integrate the adapter, build with `gateway` for text or `voice` for text plus voice. The host passes a local `ReplyEngine`, starts the returned Serenity client, and owns its graceful shutdown. The Windows desktop shell does not currently initialize this adapter.

## Text

The gateway listens for direct mentions and registers `/ask` in configured guilds only. Responses stay in the original channel or thread and never trigger mentions. No privileged Message Content intent is requested. Owner-directed cross-channel message delivery is a separate capability and is not exposed here.

## Voice

`build_client_with_voice` requires an explicit allowlist of voice channels. The host can use `/join`, `/leave` or `/follow`; follow only operates within the server where enabled. If the owner leaves an approved call, audio consent immediately expires. Soulbot will not join rooms that do not allow it to announce itself in the room's text chat. Only use ordinary voice channels where Soulbot can View, Connect, Speak and Send Messages. Transport, codec, and DAVE support are delegated to [Songbird](https://github.com/serenity-rs/songbird/releases) 0.6.1.

Each speaker must use `/voice-consent` from the active call before Soulbot hands audio to the host application. The default is off. Live transcription and archival are distinct choices; a new session does not inherit them. The bounded receiver yields identified, interleaved stereo PCM16 frames at 48 kHz. The host must recheck `VoiceFrame::consent_now` before using queued audio and again before committing any transcript. No raw audio is stored by this crate. The host can send local synthesis through `VoiceEndpoint::play`, which rejects stale voice routes, and use the returned track handle for cancellation. Local STT/TTS, turn detection and archival UI must be wired by the host; they are not implemented here.

## Configuration and verification

Pass the Discord owner account ID, permitted guild IDs and, for voice, permitted guild/channel pairs. Provide `SOULBOT_DISCORD_TOKEN` to the host through a local secret manager on a real installation. Never paste the token into chat or put it in source. Neither tests nor compile checks need it.

- `cargo test --locked --features gateway` tests the text integration boundary.
- `cargo test --locked --features voice` also tests consent and frame invalidation. The bundled Opus dependency needs CMake and a native C/C++ toolchain.
- Live multi-guild gateway behavior, voice connection, end-to-end speech and Windows installation are not verified.
