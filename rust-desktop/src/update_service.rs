//! Release-only native updater. No JavaScript plugin permissions are needed.
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    Busy,
    Updating,
    Unavailable,
}

#[derive(Default)]
struct State {
    active: usize,
    preparing: bool,
    installing: bool,
}

#[derive(Clone, Default)]
pub struct UpdateGate(Arc<Mutex<State>>);

#[must_use]
pub struct ActivityLease(UpdateGate);
#[must_use]
pub struct Preparation(UpdateGate);
#[must_use]
pub struct InstallLease(UpdateGate);

impl UpdateGate {
    /// Hold for the entire lifetime, including startup and shutdown, of an operation
    /// that must not be interrupted by replacing or restarting the app.
    pub fn activity(&self) -> Result<ActivityLease, Blocked> {
        let mut state = self.0.lock().map_err(|_| Blocked::Unavailable)?;
        if state.installing { return Err(Blocked::Updating); }
        state.active = state.active.checked_add(1).ok_or(Blocked::Unavailable)?;
        Ok(ActivityLease(self.clone()))
    }

    /// Check/download may coexist with activity, but an existing preparation or
    /// installation may not run in parallel.
    fn prepare(&self) -> Result<Preparation, Blocked> {
        let mut state = self.0.lock().map_err(|_| Blocked::Unavailable)?;
        if state.installing || state.preparing { return Err(Blocked::Updating); }
        state.preparing = true;
        Ok(Preparation(self.clone()))
    }
}

impl Preparation {
    /// Atomically checks the same state consulted by activity(), so a new operation
    /// cannot start between the idle check and the installer launch.
    fn install(self) -> Result<InstallLease, Blocked> {
        let gate = self.0.clone();
        let mut state = gate.0.lock().map_err(|_| Blocked::Unavailable)?;
        if state.active != 0 { return Err(Blocked::Busy); }
        state.installing = true;
        drop(state);
        Ok(InstallLease(gate))
    }
}

impl Drop for ActivityLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.0.lock() { state.active -= 1; }
    }
}
impl Drop for Preparation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.0.lock() { state.preparing = false; }
    }
}
impl Drop for InstallLease {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.0.lock() { state.installing = false; }
    }
}

#[cfg(all(windows, feature = "release-updater"))]
mod release {
    use super::{Blocked, UpdateGate};
    use reqwest::Url;
    use std::time::Duration;
    use tauri::{AppHandle, Runtime};
    use tauri_plugin_updater::UpdaterExt;

    pub enum Outcome {
        Current,
        Deferred,
        InstallerLaunched,
    }

    fn trusted_https(value: &str) -> Result<Url, &'static str> {
        let url = Url::parse(value).map_err(|_| "Invalid update URL.")?;
        if url.scheme() != "https" || url.host_str().is_none()
            || !url.username().is_empty() || url.password().is_some()
            || url.port().is_some() || url.query().is_some() || url.fragment().is_some()
            || url.as_str() != value || !url.path().bytes().all(|c|
                c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.'))
            || url.path().split('/').any(|p| matches!(p, "." | ".."))
        { return Err("Update URLs must be canonical public HTTPS paths."); }
        Ok(url)
    }

    fn endpoint() -> Result<Url, &'static str> {
        let endpoint = trusted_https(option_env!("SOULBOT_RELEASE_ENDPOINT")
            .ok_or("Updater unavailable: no release endpoint configured at build time.")?)?;
        let prefix = asset_prefix()?;
        if endpoint.origin() != prefix.origin() || !endpoint.path().ends_with("/latest.json") {
            return Err("Release manifest must use the approved distribution origin.");
        }
        Ok(endpoint)
    }

    fn asset_prefix() -> Result<Url, &'static str> {
        let prefix = trusted_https(option_env!("SOULBOT_RELEASE_ASSET_PREFIX")
            .ok_or("Updater unavailable: no asset prefix configured at build time.")?)?;
        if !prefix.path().ends_with('/') || prefix.path() == "/" {
            return Err("Release assets require a dedicated directory.");
        }
        Ok(prefix)
    }

    fn approved_asset(url: &Url, prefix: &Url) -> bool {
        trusted_https(url.as_str()).is_ok() && url.origin() == prefix.origin()
            && url.path().strip_prefix(prefix.path()).is_some_and(|name|
                !name.is_empty() && !name.contains('/') && name.ends_with(".exe")
                && name.as_bytes()[0].is_ascii_alphanumeric())
    }

    pub fn configured<R: Runtime>(app: &AppHandle<R>) -> bool {
        !cfg!(debug_assertions) && release_settings(app).is_ok()
    }

    fn release_settings<R: Runtime>(app: &AppHandle<R>) -> Result<Url, &'static str> {
        let settings = app.config().plugins.0.get("updater").ok_or("Updater is not configured.")?;
        if settings.get("requireSignedVersion").and_then(|v| v.as_bool()) != Some(true)
            || settings.get("pubkey").and_then(|v| v.as_str()).is_none_or(|key| key.trim().is_empty())
            || ["allowDowngrades", "dangerousInsecureTransportProtocol",
                "dangerousAcceptInvalidCerts", "dangerousAcceptInvalidHostnames"]
                .iter().any(|key| settings.get(key).is_some_and(|value| value.as_bool() != Some(false)))
        {
            return Err("Updater requires keys, signed versions, and safe HTTPS configuration.");
        }
        endpoint()
    }

    /// Call from a trusted native action. Feed contents, URLs and signatures never
    /// come from the webview. Hold the gate until Tauri launches the installer.
    pub async fn check_and_apply<R: Runtime>(
        app: &AppHandle<R>, gate: &UpdateGate,
    ) -> Result<Outcome, &'static str> {
        if cfg!(debug_assertions) {
            return Err("The updater is disabled in development builds.");
        }
        let release_endpoint = release_settings(app)?;
        let preparation = match gate.prepare() {
            Ok(lease) => lease,
            Err(Blocked::Updating | Blocked::Busy) => return Ok(Outcome::Deferred),
            Err(Blocked::Unavailable) => return Err("Updater state is unavailable."),
        };
        let updater = app.updater_builder()
            .endpoints(vec![release_endpoint]).map_err(|_| "Invalid updater configuration.")?
            .timeout(Duration::from_secs(90))
            .configure_client(|client| client.https_only(true)
                .redirect(reqwest::redirect::Policy::none()))
            .build().map_err(|_| "Updater not configured for this release.")?;
        let Some(update) = updater.check().await.map_err(|_| "Could not check the release manifest.")?
        else { return Ok(Outcome::Current); };
        if !approved_asset(&update.download_url, &asset_prefix()?) {
            return Err("Release payload is outside the approved HTTPS asset directory.");
        }
        let bytes = update.download(|_, _| {}, || {}).await
            .map_err(|_| "Update download or signature verification failed.")?;
        let _install = match preparation.install() {
            Ok(lease) => lease,
            Err(Blocked::Busy | Blocked::Updating) => return Ok(Outcome::Deferred),
            Err(Blocked::Unavailable) => return Err("Updater state is unavailable."),
        };
        // Official install verifies again before invoking the platform installer.
        update.install(bytes).map_err(|_| "The signed update could not be installed.")?;
        Ok(Outcome::InstallerLaunched)
    }
}

#[cfg(all(windows, feature = "release-updater"))]
pub use release::{Outcome, check_and_apply, configured};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn background_download_deferred_if_new_capture_or_download_starts() {
        let gate = UpdateGate::default();
        let prepare = gate.prepare().unwrap();
        let talk = gate.activity().unwrap();
        let download = gate.activity().unwrap();
        assert!(matches!(gate.prepare(), Err(Blocked::Updating)));
        drop(talk);
        assert!(matches!(prepare.install(), Err(Blocked::Busy)));
        drop(download);
        assert!(gate.prepare().unwrap().install().is_ok());
    }

    #[test]
    fn exclusive_install_blocks_new_activity_through_installer_and_releases_on_error() {
        let gate = UpdateGate::default();
        let install = gate.prepare().unwrap().install().unwrap();
        let other_thread = gate.clone();
        std::thread::spawn(move || {
            assert!(matches!(other_thread.activity(), Err(Blocked::Updating)));
            assert!(matches!(other_thread.prepare(), Err(Blocked::Updating)));
        }).join().unwrap();
        drop(install);
        assert!(gate.activity().is_ok());
    }

    #[test]
    fn fake_download_and_installer_never_launch_for_unverified_or_busy() {
        let gate = UpdateGate::default();
        let launched = AtomicUsize::new(0);
        let fake_run = |signed: bool| {
            let preparing = gate.prepare().unwrap();
            if !signed { return None; } // Fake backend rejected it before it could return bytes.
            let _install = preparing.install().ok()?;
            launched.fetch_add(1, Ordering::SeqCst);
            Some(())
        };
        assert_eq!(fake_run(false), None);
        let busy = gate.activity().unwrap();
        assert_eq!(fake_run(true), None);
        drop(busy);
        assert_eq!(fake_run(true), Some(()));
        assert_eq!(launched.load(Ordering::SeqCst), 1);
    }
}
