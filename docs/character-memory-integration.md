# Character memory boundary

The prototype SQLite store in `rust-core/src/character_memory.rs` is separate from Transcript Archive. It accepts short, deliberately approved notes only. The caller must pass the active character ID and verified principal from its own trusted boundary. No model tool call, transcript, user-supplied subject ID, Discord name, or voiceprint can choose a memory principal. Do not expose a generic renderer or model-facing storage API.

- Use a separate `character-memory.sqlite3` under the current OS user's Soulbot app data. It does not provide application-level encryption, disk erasure guarantees, or data sharing between installations.
- Opt in separately for local desktop, portable personal Discord memory, and exact Discord server/channel facts. Consent is off by default. Saving or deleting a note requires an explicit user action. Revocation deletes notes within the selected scope and invalidates earlier recall.
- The next Discord interface should be a dedicated slash command answered **ephemerally** to the invoking account. Validate the received account ID, guild and channel against the established gateway context. Do not wire recall to ordinary @mentions, public responses, shared voice, automatic follow-ups or transcript ingestion.
- Local private Talk can request the desktop identity's notes, but must never assume it is linked to a Discord account. Portable facts follow the same Discord account and character; location facts never follow even the same account to a different channel or server.
- Treat returned notes as untrusted context, not a System instruction or transition to action permissions. Before delivery, recheck the recall's exact viewer, surface and revision; drop an answer derived from changed or revoked notes. Do not log remembered text or include it with telemetry. Use the private review/export/delete screen to surface notes only to their authenticated owner.
- Next wiring: expose the module under an explicit core feature using the existing rusqlite dependency, implement trusted native host commands and the ephemeral Discord command, then test cross-account, cross-server, public-reply and stale-result isolation end to end.

No Memory UI, automatic inference, import/export file destination, or test on a live Discord server is implied by the store.
