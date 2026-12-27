//! Local explicit grants. Discord roles, membership and host choices are not consent.
use soulbot_core::discord::{Snowflake, VoiceConsent};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const POLICY_VERSION: u64 = 1;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Key {
    pub bot: Snowflake,
    pub guild: Snowflake,
    pub account: Snowflake,
}

impl Key {
    pub fn new(bot: Snowflake, guild: Snowflake, account: Snowflake) -> Option<Self> {
        (bot != 0 && guild != 0 && account != 0 && bot != account)
            .then_some(Self { bot, guild, account })
    }

    fn path(self, root: &Path) -> PathBuf {
        root.join(format!("{}-{}-{}.grant", self.bot, self.guild, self.account))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Grant {
    pub scope: VoiceConsent,
    granted_at_ms: u64,
}

pub(crate) fn load(root: &Path, key: Key) -> io::Result<Option<Grant>> {
    let path = key.path(root);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() && metadata.len() <= 256 => metadata,
        Ok(_) => return Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut record = String::new();
    File::open(path)?.take(257).read_to_string(&mut record)?;
    if record.len() as u64 != metadata.len() {
        return Ok(None);
    }
    let mut fields = record.split_ascii_whitespace();
    let mut num = || fields.next()?.parse::<u64>().ok();
    let version = num();
    let bot = num();
    let guild = num();
    let account = num();
    let timestamp = num();
    if version != Some(POLICY_VERSION) || bot != Some(key.bot) || guild != Some(key.guild)
        || account != Some(key.account)
    {
        return Ok(None);
    }
    let mut scope = match fields.next() {
        Some("live") => Some(VoiceConsent::LiveOnly),
        Some("archive") => Some(VoiceConsent::LiveAndArchive),
        Some("all") => Some(VoiceConsent::All),
        Some("off") => Some(VoiceConsent::None),
        _ => None,
    };
    if fields.next().is_some() { scope = None; }
    Ok(scope.zip(timestamp.filter(|ts| *ts != 0)).map(|(scope, granted_at_ms)| Grant {
        scope, granted_at_ms,
    }))
}

pub(crate) fn save(root: &Path, key: Key, scope: VoiceConsent) -> io::Result<()> {
    let scope = match scope {
        VoiceConsent::LiveOnly => "live",
        VoiceConsent::LiveAndArchive => "archive",
        VoiceConsent::All => "all",
        VoiceConsent::None => return revoke(root, key),
    };
    save_record(root,key,scope)
}

pub(crate) fn deny(root:&Path,key:Key)->io::Result<()> {save_record(root,key,"off")}
fn save_record(root:&Path,key:Key,scope:&str)->io::Result<()> {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_millis();
    fs::create_dir_all(root)?;
    // Remove any previous broader grant first; a failed write cannot leave it active.
    revoke(root, key)?;
    let temp = root.join(format!(".{}-{}.tmp", std::process::id(), TEMP_ID.fetch_add(1, Ordering::Relaxed)));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let written = (|| {
        writeln!(file, "{POLICY_VERSION} {} {} {} {ts} {scope}", key.bot, key.guild, key.account)?;
        file.sync_all()
    })();
    drop(file);
    let result = written.and_then(|_| fs::rename(&temp, key.path(root)));
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

pub(crate) fn revoke(root: &Path, key: Key) -> io::Result<()> {
    match fs::remove_file(key.path(root)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_scope_survives_reload_but_version_mismatch_and_revocation_fail_closed() {
        let root = std::env::temp_dir().join(format!(
            "soulbot-voice-grants-{}-{}", std::process::id(), TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let key = Key::new(5, 10, 3).unwrap();
        assert_eq!(load(&root, key).unwrap(), None);
        save(&root, key, VoiceConsent::LiveAndArchive).unwrap();
        let other = Key::new(6, 10, 3).unwrap();
        let other_guild = Key::new(5, 11, 3).unwrap();
        let other_account = Key::new(5, 10, 4).unwrap();
        assert_eq!(load(&root, key).unwrap().unwrap().scope, VoiceConsent::LiveAndArchive);
        assert_eq!(load(&root, other).unwrap(), None);
        assert_eq!(load(&root, other_guild).unwrap(), None);
        assert_eq!(load(&root, other_account).unwrap(), None);
        fs::copy(key.path(&root), other.path(&root)).unwrap();
        assert_eq!(load(&root, other).unwrap(), None);
        save(&root, key, VoiceConsent::LiveOnly).unwrap();
        assert_eq!(load(&root, key).unwrap().unwrap().scope, VoiceConsent::LiveOnly);
        fs::write(key.path(&root), "0 5 10 3 1 archive\n").unwrap();
        assert_eq!(load(&root, key).unwrap(), None);
        save(&root, key, VoiceConsent::LiveOnly).unwrap();
        revoke(&root, key).unwrap();
        revoke(&root, key).unwrap();
        assert_eq!(load(&root, key).unwrap(), None);
        fs::remove_dir_all(&root).unwrap();
    }
}
