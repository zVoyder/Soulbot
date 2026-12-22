# Release updater integration candidate

The native Rust updater is wired behind the **opt-in** Windows Cargo feature `release-updater`. Default builds have no updater dependency, feed, key, webview permission, or update menu. Even when the feature is present, debug or nonconfigured builds cannot poll for or install updates.

## Release-only changes

1. Build on Windows with Rust 1.94 or newer and Tauri CLI 2.12 or newer so the official bundler includes the version in the signed comment. Keep Cargo's default features unchanged. The signed release may explicitly turn on `release-updater`, with optional `discord` kept independent.
2. Keep the updater native-only. Do not add updater permissions to the webview capability or expose caller-controlled URLs, keys, signatures, executables, or file paths.
3. The open workspace (including any pending browser microphone prompt), desktop capture and pending engine workers, Discord service and detached engine workers, model downloads, native credential dialogs, and profile/history mutations already share an activity gate. Any future operation that cannot survive a restart must hold an activity lease as well.
4. A configured signed build checks automatically 30 seconds after launch and every six hours thereafter. The native tray also offers "Check for updates"; it is absent in unsigned or debug builds. The workspace must be closed to the tray and other work must be idle. If deferred, close the workspace, stop active work, and use the tray action again or wait for the next automatic check. Windows exits the app only after the updater launches the installer.
5. The release builder must supply the confirmed public HTTPS manifest in compile-time `SOULBOT_RELEASE_ENDPOINT` and the same-origin dedicated immutable payload directory in `SOULBOT_RELEASE_ASSET_PREFIX`. Never insert a sample or unverified domain. Set `bundle.createUpdaterArtifacts = true` only in the signed release config. Supply the actual release Tauri **public** key to `plugins.updater.pubkey`, set `plugins.updater.requireSignedVersion = true`, leave `allowDowngrades` and every dangerous TLS option off, and use `plugins.updater.windows.installMode = "passive"`. The backend accepts only this exact trusted origin and payload directory; redirects and runtime feed overrides are disabled. Cloudflare Pages hosts the portal; a dedicated Worker backed by private R2 can serve the feed and payloads once account availability is confirmed. Private signing material goes only in the authorized CI secret store (not in code, logs, setup UI, or chat). Tauri package signatures and Windows Authenticode are distinct.
6. Generate `latest.json` with official tooling, publishing it alongside the matching stable NSIS asset and signature only after all assets are ready. Validate correct artifacts, public URLs and asserted signed versions before making latest. Staging and prerelease must use an isolated authorized feed before enabling stable. The official download API buffers the installer; keep release payload size controlled in CI and keep large engines/models in separate packages.

## Verification to run before release

- `rustc --edition=2024 --test src/update_service.rs` exercises the gate with concurrent activities and an intentionally fake verification/installer backend. It does not validate production signatures or install anything.
- On a disposable native Windows test environment with test signing material in its secret store, verify real signed N → N+1, current/N-1, altered payload, and valid old payload paired with a higher manifest version. The last three must not install. Also test TLS/redirect failure, idle arming races with Talk and Discord, stopping work after a deferred update, and app restart/preservation of profiles and installed models.
- Only advertise an automatic updater after the signed two-version test and public release checks pass. No updater keys or feed have been provisioned by this integration candidate.

Primary references: [Tauri updater guide](https://v2.tauri.app/plugin/updater/), [Tauri CLI 2.12 signed versions](https://tauri.app/release/tauri-cli/v2.12.0/), [pinned updater API](https://docs.rs/tauri-plugin-updater/2.14.1/tauri_plugin_updater/).

For the complete qualified-speech installer, `tools/prepare-signed-release-config.py`
creates a fresh overlay combining the verified resource layout, real updater public
key, strict signed-version setting, and a fixed HTTPS distribution endpoint. Supply
only the public key file; keep the private key and password in protected build
storage. The script validates key format, not a signature or successful update.
Use `SOULBOT_RELEASE_ENDPOINT` and `SOULBOT_RELEASE_ASSET_PREFIX` with the exact same approved URLs at build time. Do not configure production auto-updates against the private development
repository or a nonexistent/unverified public feed. A private QA build is not a
published stable release.
