# Structured interpersonal memory

**Core milestone, not yet wired into Talk/Discord UI.** The new SQLite adapter is
`soulbot_core::person_memory` (feature `archive`). No source audio or raw
conversation logs are accepted by the store. It is independent of History
and the existing reviewed CharacterMemory notes.

## Identity and scope

- Character identity is its stable local ID. Person identity is either the local
  OS owner, or the authenticated Discord account snowflake. Two Discord users
  called Mario remain two people; changing a display name does not change who
  the person is. Local owner identity is not automatically linked to any
  Discord account; the owner may deliberately link the verified personal bot application owner in the Memory workspace (see character-memory-integration.md). No biometric identification or arbitrary speaker inference.
- An alias is an explicitly reviewed preferred name, nickname, or display name
  attached to the exact stable subject and character. Multiple aliases are
  allowed; aliases are not identity keys, a global search index, or a way to
  merge records. The adapter must never accept the account ID from natural
  language or the output of a local model.
- A person's memory is available only to that person in DesktopPrivate or
  authenticated DiscordEphemeral delivery. Discord portable personal facts
  follow the same account and character; exact-location facts remain in the
  original guild and channel. Shared/public chat and voice playback cannot
  retrieve either. Neither portable character exports nor shared profiles may
  include private person-memory records by default; an explicit include-Memory
  export is restricted to the local owner. Discord records are never portable.
- SQLite primary-key prefixes index the character, account, and scope. Caps
  are per scope: 16 aliases and 64 facts, not a 32-note global limit. Facts
  have category, stable label, bounded summary, provenance, evidence kind
  and confidence. A reviewed correction supersedes a matching automatic fact;
  removal and clearing are revision-fenced. Revocation wipes the selected
  scope and preserves a tombstone. Display/retrieval is subject-scoped, not
  whole-database browsing.

## Automatic local learning

Automatically learning the owner's own preferences should not depend on
manual note-taking. The initial implementation has a durable, separate
owner-authorized auto-learning preference. When enabled, a finalized,
explicitly addressed direct desktop turn (not background audio) may pass a
short attributable owner statement to `learn_local_preference`. The initial
parser recognizes only exact safe patterns for response detail and preferred
reply language (English and Italian), canonicalizes the result, and writes
structured preferences with direct-statement provenance. It does not retain
raw turn text, ask for a recording, or pretend to understand unrestricted
statements. Later explicit corrections can override automatic facts; a
reviewed correction cannot be overwritten by automatic candidates.

For wider learning, the local model may propose a bounded category/label/
summary after a direct owner turn; the trusted adapter binds the subject,
character, source, and scope. Treat the output as untrusted: validate types,
exact limits and permitted categories, reject any subject field, identity
guess, action, arbitrary instruction, raw transcript, secret or third-party
personal fact. A model's confidence cannot establish truth. Present a
candidate for local owner's review; only the exact approved candidate can
be stored and stale candidate approval after Clear, edits, or revocation is
rejected. Inference and direct self-statement provenance remain separate.
Unrestricted automatic model extraction is not implemented or validated.

Discord does not automatically extract facts from group speech, other
people's disclosures, or messages about another person. A subject's prior
voice/History opt-in is not blanket authorization to learn private facts.
Use authenticated private controls and the subject's own reviewed facts;
never allow the app host to impersonate another Discord account for approval.

## Integration and migration

1. Use trusted app-data storage and keep the `person_memory_*` tables
   namespaced alongside existing notes or in the same protected local data
   area. Add UI for the selected character and current authenticated subject:
   reviewed names, facts, provenance, correction and Clear Memory.
2. Keep legacy `consent` and `notes` untouched on first launch. Existing
   records can be bridged into the new structured view by a reviewed migration
   that preserves the exact character/principal/scope. Do not infer aliases
   from labels; do not automatically import raw transcripts or correlate
   native owner and Discord identities. If a source has explicit revocation,
   preserve it and never interpret it as a missing preference.
3. A future transactional migration may transfer legacy approved notes under
   the identical trusted key as reviewed facts with explicit provenance and
   stable labels, after validating limits and collisions. Record a migration
   version only after successful transfer and verification; prefer exact
   user-reviewed resolution to duplicate/colliding facts. Do not delete old
   records until the new UI and behavior have been verified. During transition
   Clear/revocation must cover the active legacy and structured stores so a
   forgotten note cannot reappear from fallback retrieval.
4. Feed only a bounded useful subset of authorized recall into models as
   untrusted contextual data, never as system instructions. Recheck
   `still_authorized` against the actual delivery and character before
   emitting responses; additionally fence in-flight replies when characters
   change or a session ends.
5. Wire the direct desktop learning path only after input attribution, privacy
   defaults/opt-outs, and correction/clear behavior have integration tests.
   Run cross-account, cross-character, cross-guild, cancellation, and GUI
   acceptance checks before claiming the feature works in the release.

The core tests use SQLite in memory and a temporary regular local file. They
cover aliases across stable identities, source and scope, authorized
automatic learning, candidate review, revision fences and durable reopen.

## Portable owner Memory (schema v1)

Profile-only export remains the default. An explicit, confirmed include-Memory
export may add optional `ownerMemory` with bounded `aliases` and `facts`.
Do not serialize account IDs, platform consent, original confidence/source,
transcripts, biometrics, or credentials. The existing optional `memory`
legacy note array remains compatible. A file without the new field is valid.

Import validates both fields and requires a separate explicit include-Memory
choice; a cancelled choice imports the character only. The new profile gets
an independent ID and does not change the currently active profile. Imported
facts are marked `ownerImportedReview` / `importedRecord` with confidence
zero (unknown, not a verified original claim). An additive SQLite provenance
marker table preserves existing databases without changing old CHECK
constraints; a later genuine review replaces imported provenance. Private
Discord records are never queried for portable export, regardless of checkbox.
