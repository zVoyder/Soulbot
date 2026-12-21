# Soulbot

Soulbot is a local voice companion for Windows. Press **Talk** to speak to a character on your PC without a Discord account. Discord is an optional additional place to use the same character. Speech recognition, language models, and voice synthesis run on your PC. Discord audio still travels through Discord when you use that integration.

## Development status

This prototype contains a tested turn coordinator, on-demand runtime state machine, and consent-scoped SQLite memory. The Windows microphone, app installer, and live Discord round-trip are not yet verified.

```sh
npm test
```

Node 24.17+ is the development baseline. The tests cover the latest addressed request, overlapping speakers, stale responses, persona switching, idle startup, independent desktop voice, and memory isolation/revocation.

See the [architecture and acceptance checks](docs/architecture.md).

The English [portal draft](portal/index.html) is staged for GitHub Pages. See the [release checklist](docs/release-checklist.md) for the Windows installer and automatic update gates.
