# Soulbot manual public beta distribution

Owner approved the exact unsigned Windows 0.1.8 QA installer on 2026-12-23 for manual public beta release. No updater artifact, signature, or `/updates/latest.json` is provided. Do not use this as a production signed-update path. The signed future-release recipe in `cloudflare-static` is unchanged.

- Installer: `Soulbot-0.1.8-beta-win-x64-setup.exe`, 297432148 bytes.
- SHA-256: `49eb47bf6d26663e7a0e6f7d178f6ae998099d2bb7577402fe48d76b1bc055b2`.
- Public Worker: `soulbot-beta-downloads` (separate from Crownfall and any future signed update Worker).
- Exact artifact and checksum are the only release assets. No private source or credentials deployed; no R2 storage, paid-plan activation or bindings besides Static Assets.
- The portal must explicitly mark the installer unsigned, advise users to verify SHA-256, and state that automatic updates are unavailable. Do not direct users to bypass OS/browser security protections.

`node stage.mjs LOCAL_EXE VERSION EXPECTED_SHA256 NEW_DIRECTORY` splits the exact installer into 20 MiB assets. `node --test worker.test.mjs` exercises full/partial bytes, HEAD, private chunk routes, no updater manifest, and malformed range rejection. Production uses `FixedLengthStream` with asynchronous asset reads held in the request context. Missing/truncated parts abort instead of returning an apparently valid shorter file.

Deploy only the dedicated Worker with the existing owner account after checking request and asset limits. Verify public HTTPS full-download SHA and a range crossing a 20 MiB boundary before exposing a portal link. The versioned URL is immutable, so never modify bytes published under this name.
