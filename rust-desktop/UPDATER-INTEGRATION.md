# Release updater integration candidate

The native Rust updater in `src/update_service.rs` is intentionally **not wired into existing application files** until the Windows runtime and release workflows are coordinated. Preview/default builds have no updater dependency, feed, key, webview permission, or claimed automatic update.

## Release-only changes

1. Declare optional dependencies/features in the desktop manifest (verified against Tauri's public Rust API for the pinned updater):
   ```toml
   [features]
   release-updater = ["dep:reqwest", "dep:tauri-plugin-updater"]

   [target.'cfg(windows)'.dependencies]
   reqwest = { version = "0.13", default-features = false, optional = true }
   tauri-plugin-updater = { version = "=2.14.1", default-features = false, features = ["native-tls"], optional = true }
   ```
   Use Tauri CLI 2.12 or newer so the official bundler includes the version in the signed comment.
2. Keep Cargo's default features unchanged. Import `mod update_service`. On Windows release builds, register the official `tauri_plugin_updater::Builder::new().build()` with the native builder. Do **not** add updater permissions to the webview capability: only native code should check/download/install. Do not expose a caller-controlled URL, key, signature, shell command or path.
3. Manage a single shared `UpdateGate`. Acquire and retain the activity lease across each running instance of:
   - desktop capture **starting** → Talk active → late local worker unwound,
   - optional Discord service **connecting** → online → transport and tasks stopped,
   - model installation **staging** → committed/cancelled and cleaned,
   - any other long native write that cannot be interrupted.
   Acquire each lease before allocating or starting the protected operation; retain it across any asynchronous handoffs. Release when the operation truly ends. A check of a boolean or of the tray label instead does not close the race. For profile/history mutations, hold the gate through each write as well.
4. Trigger `check_and_apply(app.handle(), &gate)` through the trusted native tray update action or a native startup/idle timer. Use a single non-blocking task; report current/deferred/error states without releasing user activity. Do not spin on deferred or network failure. The code only launches the installer after it obtains the exclusive install lease. On Windows the plugin exits the app after launching the updater installer.
5. The release builder must supply the **confirmed, public release owner/repo slug** in compile-time `SOULBOT_RELEASE_REPOSITORY`. Never insert a sample/default owner's repo. Set `bundle.createUpdaterArtifacts = true` only in the signed release config. Supply the actual release Tauri **public** key to `plugins.updater.pubkey`, set `plugins.updater.requireSignedVersion = true`, leave `allowDowngrades` and every dangerous TLS option off, and use `plugins.updater.windows.installMode = "passive"`. The backend constructs the public GitHub Releases URL from the slug; no runtime feed override. Private signing material goes only in the authorized CI secret store (not in code, logs, setup UI, or chat). Tauri package signatures and Windows Authenticode are distinct.
6. Generate `latest.json` with official tooling, publishing it alongside the matching stable NSIS asset and signature only after all assets are ready. Validate correct artifacts, public URLs and asserted signed versions before making latest. Staging and prerelease must use an isolated authorized feed before enabling stable. The official download API buffers the installer; keep release payload size controlled in CI and keep large engines/models in separate packages.

## Verification to run before release

- `rustc --edition=2024 --test src/update_service.rs` exercises the gate with concurrent activities and an intentionally fake verification/installer backend. It does not validate production signatures or install anything.
- On a disposable native Windows test environment with test signing material in its secret store, verify real signed N → N+1, current/N-1, altered payload, and valid old payload paired with a higher manifest version. The last three must not install. Also test TLS/redirect failure, idle arming races with Talk and Discord, stopping work after a deferred update, and app restart/preservation of profiles and installed models.
- Only advertise an automatic updater after the signed two-version test and public release checks pass. No updater keys or feed have been provisioned by this integration candidate.

Primary references: [Tauri updater guide](https://v2.tauri.app/plugin/updater/), [Tauri CLI 2.12 signed versions](https://tauri.app/release/tauri-cli/v2.12.0/), [pinned updater API](https://docs.rs/tauri-plugin-updater/2.14.1/tauri_plugin_updater/).
