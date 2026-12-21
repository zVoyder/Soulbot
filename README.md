# Soulbot

Soulbot is a local voice companion for Windows. Press **Talk** to speak to a character on your PC without a Discord account. Discord is an optional additional place to use the same character. Speech recognition, language models, and voice synthesis run on your PC. Discord audio still travels through Discord when you use that integration.

## Development status

This is a development build, not a release. The desktop Talk window is wired to local Whisper, llama-server and Piper. Automated checks exercise the Talk pipeline against subprocess fixtures; real model inference, Windows microphone and playback, an installable release and a live Discord session are not yet verified. The session transcript on this screen is temporary; the separate archive backend does not automatically archive desktop or Discord audio.

```sh
npm test
```

Node 24.17+ is the development baseline. The tests cover the latest addressed request, overlapping speakers, stale responses, persona switching, idle startup, independent desktop voice, and memory isolation/revocation.

## Windows development smoke test

1. Install Node 24.17+ and run `npm ci`.
2. Get the official [whisper.cpp](https://github.com/ggml-org/whisper.cpp/releases) and [llama.cpp](https://github.com/ggml-org/llama.cpp/releases) Windows binaries (choose a CPU or GPU build appropriate to the PC). Install the [Piper CLI](https://github.com/OHF-Voice/piper1-gpl/blob/main/docs/CLI.md) in a local Python environment and download its paired voice/config. Use licensed models from the [pinned catalogue](models/catalog.json) or trusted local files. No Discord credentials are needed.
3. Copy [engine-paths.example.json](desktop/engine-paths.example.json) to a local file outside Git and edit the absolute paths. For modern Piper use the local Python executable with `driver: "python-module"`, which runs the documented `piper_tts` module; for a native Piper CLI select `"cli"`. Confirm each engine is runnable on this PC before opening Soulbot.
4. In PowerShell, set `$env:SOULBOT_DEV_CONFIG = 'C:/path/to/engine-paths.json'` and run `npm run dev:desktop`. Models are not loaded until a spoken utterance is submitted. The app closes the audio route when stopped or closed.
5. Select devices, press **Talk**, ask a short question in Italian or English, check the caption and played response, and verify barge-in and Stop. Test with Discord closed. This manual real-device check is the next Windows acceptance step, not a completed result.

The development adapter writes bounded temporary WAV files for the local CLI engines and normally removes them on completion or cancellation. It does not retain those files as an audio archive. No model download or voice history should be put in Git.

See the [architecture and acceptance checks](docs/architecture.md).

The English [portal draft](portal/index.html) is staged for GitHub Pages. See the [release checklist](docs/release-checklist.md) for the Windows installer and automatic update gates.
