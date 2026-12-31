//! Desktop-owned transcript history wiring. No renderer-supplied route or speaker is trusted.
use crate::library::Library;
use serde::Serialize;
use soulbot_core::profiles::Profile;
use soulbot_core::transcript_archive::{
    ArchiveEntry, ArchiveScope, ArchiveSource, FinalCaption, TranscriptArchive,
};
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

const DEFAULT_CHARACTER: &str = "desktop-default";
const OWNER_SPEAKER: &str = "desktop-owner";
const HISTORY_LIMIT: usize = 80;

#[derive(Clone, Debug)]
pub struct DesktopPersona {
    scope: ArchiveScope,
    name: String,
}
impl DesktopPersona {
    pub fn from_library(library: &Library) -> Self {
        Self::from_profile(library.active().as_ref())
    }
    pub fn from_profile(active: Option<&Profile>) -> Self {
        Self {
            name: active
                .map(|p| p.name_for_talk())
                .unwrap_or_else(|| "Soulbot (host default)".into()),
            scope: ArchiveScope {
                persona_id: active
                    .map(|p| p.id.clone())
                    .unwrap_or_else(|| DEFAULT_CHARACTER.into()),
                speaker_id: OWNER_SPEAKER.into(),
                source: ArchiveSource::Desktop,
            },
        }
    }
    pub fn check(&self, expected: &str) -> Result<(), String> {
        if self.scope.persona_id == expected {
            Ok(())
        } else {
            Err("The active companion changed. Refresh History and try again.".into())
        }
    }
}
#[derive(Clone)]
pub struct ArchiveTicket {
    scope: ArchiveScope,
    generation: u64,
}

struct ArchiveState {
    database: Option<TranscriptArchive>,
    generation: u64,
}
pub struct DesktopArchive {
    path: PathBuf,
    state: Mutex<ArchiveState>,
    legacy_scopes: Vec<ArchiveScope>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    id: String,
    text: String,
    timestamp_ms: i64,
}
impl From<ArchiveEntry> for HistoryEntry {
    fn from(entry: ArchiveEntry) -> Self {
        Self {
            id: entry.id,
            text: entry.text,
            timestamp_ms: entry.timestamp_ms,
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySnapshot {
    persona_id: String,
    persona_name: String,
    archive_enabled: bool,
    entries: Vec<HistoryEntry>,
}
impl DesktopArchive {
    pub fn new(path: PathBuf, legacy_profiles: &[Profile]) -> Self {
        let mut legacy_scopes=vec![DesktopPersona::from_profile(None).scope];
        legacy_scopes.extend(legacy_profiles.iter().map(|p|DesktopPersona::from_profile(Some(p)).scope));
        Self {
            path,
            legacy_scopes,
            state: Mutex::new(ArchiveState {
                database: None,
                generation: 0,
            }),
        }
    }
    fn lock(&self) -> Result<MutexGuard<'_, ArchiveState>, String> {
        self.state
            .lock()
            .map_err(|_| "Local transcript history needs to be reopened.".into())
    }
    fn database<'a>(
        &self,
        state: &'a mut ArchiveState,
        create: bool,
    ) -> Result<Option<&'a TranscriptArchive>, String> {
        if state.database.is_none() {
            let pre_existing=match std::fs::symlink_metadata(&self.path) {
                Err(error) if error.kind()==std::io::ErrorKind::NotFound=>false,
                Err(_)=>return Err("Could not check the local transcript archive.".into()),
                Ok(_)=>true,
            };
            if !create&&!pre_existing{return Ok(None);}
            let database=TranscriptArchive::open(&self.path).map_err(|e|e.to_string())?;
            database.migrate_desktop_defaults(if pre_existing{&self.legacy_scopes}else{&[]})
                .map_err(|e|e.to_string())?;
            state.database=Some(database);
        }
        Ok(state.database.as_ref())
    }
    pub fn ticket(&self, persona: &DesktopPersona) -> Result<Option<ArchiveTicket>, String> {
        let mut state = self.lock()?;
        let generation = state.generation;
        let allowed = self
            .database(&mut state, true)?
            .map(|db| db.establish_desktop_default(&persona.scope))
            .transpose()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        Ok(allowed.then(|| ArchiveTicket {
            scope: persona.scope.clone(),
            generation,
        }))
    }
    pub fn save_final(
        &self,
        ticket: &ArchiveTicket,
        id: &str,
        text: &str,
        capture_still_active: impl FnOnce() -> bool,
    ) -> Result<bool, String> {
        let state = self.lock()?;
        if ticket.generation != state.generation
            || !capture_still_active()
            || text.trim().is_empty()
        {
            return Ok(false);
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "The local clock could not timestamp the caption.")?
            .as_millis();
        let now =
            i64::try_from(now).map_err(|_| "The local clock could not timestamp the caption.")?;
        let caption = FinalCaption {
            id: id.into(),
            text: text.into(),
            timestamp_ms: now,
        };
        let Some(db) = state.database.as_ref() else {
            return Ok(false);
        };
        db.archive_final(&ticket.scope, &caption)
            .map_err(|e| e.to_string())
    }
    pub fn revise_final(&self,ticket:&ArchiveTicket,id:&str,original:&str,corrected:&str,still_active:impl FnOnce()->bool)->Result<bool,String>{
        let state=self.lock()?;
        if ticket.generation!=state.generation||!still_active(){return Ok(false);}
        let Some(db)=state.database.as_ref()else{return Ok(false);};
        db.revise_final(&ticket.scope,id,original,corrected).map_err(|e|e.to_string())
    }
    #[cfg(all(feature="discord",windows))]
    pub fn save_discord_final(&self,scope:ArchiveScope,text:&str)->Result<bool,String>{
        let mut state=self.lock()?;
        let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|"Invalid local clock.")?;
        static SERIAL:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
        let id=format!("discord-{}-{}",now.as_nanos(),SERIAL.fetch_add(1,std::sync::atomic::Ordering::Relaxed));
        let caption=FinalCaption{id,text:text.into(),timestamp_ms:i64::try_from(now.as_millis()).map_err(|_|"Invalid local clock.")?};
        let db=self.database(&mut state,true)?.ok_or("Archive unavailable.")?;
        db.set_consent(&scope,true).map_err(|e|e.to_string())?;
        db.archive_final(&scope,&caption).map_err(|e|e.to_string())
    }
    pub fn set_consent(&self, persona: &DesktopPersona, enabled: bool) -> Result<(), String> {
        let mut state = self.lock()?;
        if let Some(db) = self.database(&mut state, true)? {
            db.set_consent(&persona.scope, enabled)
                .map_err(|e| e.to_string())?;
        }
        state.generation = state
            .generation
            .checked_add(1)
            .ok_or("Archive consent counter exhausted. Reopen Soulbot.")?;
        Ok(())
    }
    pub fn history(
        &self,
        persona: &DesktopPersona,
        query: Option<&str>,
    ) -> Result<HistorySnapshot, String> {
        let mut state = self.lock()?;
        let (archive_enabled, entries) = if let Some(db) = self.database(&mut state, false)? {
            let enabled = db.desktop_default_enabled(&persona.scope).map_err(|e| e.to_string())?;
            let result = match query.map(str::trim).filter(|q| !q.is_empty()) {
                Some(query) => db.search(&persona.scope, query, HISTORY_LIMIT),
                None => db.list(&persona.scope, HISTORY_LIMIT),
            }
            .map_err(|e| e.to_string())?;
            (
                enabled,
                result.into_iter().map(HistoryEntry::from).collect(),
            )
        } else {
            (true, Vec::new())
        };
        Ok(HistorySnapshot {
            persona_id: persona.scope.persona_id.clone(),
            persona_name: persona.name.clone(),
            archive_enabled,
            entries,
        })
    }
    pub fn delete(&self, persona: &DesktopPersona, id: &str) -> Result<bool, String> {
        let mut state = self.lock()?;
        if let Some(db) = self.database(&mut state, false)? {
            db.delete(&persona.scope, id).map_err(|e| e.to_string())
        } else {
            Ok(false)
        }
    }
    pub fn clear(&self, persona: &DesktopPersona) -> Result<usize, String> {
        let mut state = self.lock()?;
        if let Some(db) = self.database(&mut state, false)? {
            db.clear(&persona.scope).map_err(|e| e.to_string())
        } else {
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    #[test]
    fn desktop_history_defaults_on_and_revocation_invalidates_pending_captions() {
        let dir = std::env::temp_dir().join(format!(
            "soulbot-desktop-archive-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("transcript.db");
        {
            let storage = DesktopArchive::new(path.clone(), &[]);
            let persona = DesktopPersona {
                scope: ArchiveScope {
                    persona_id: "fixture".into(),
                    speaker_id: OWNER_SPEAKER.into(),
                    source: ArchiveSource::Desktop,
                },
                name: "Fixture".into(),
            };
            assert!(storage.history(&persona,None).unwrap().archive_enabled);
            assert!(!path.exists());
            assert!(storage.ticket(&persona).unwrap().is_some());
            assert!(path.exists());
            let ticket = storage.ticket(&persona).unwrap().unwrap();
            assert!(
                storage
                    .save_final(&ticket, "first", "voice caption", || true)
                    .unwrap()
            );
            assert!(
                !storage
                    .save_final(&ticket, "stale", "stopped caption", || false)
                    .unwrap()
            );
            storage.set_consent(&persona, false).unwrap();
            storage.set_consent(&persona, true).unwrap();
            assert!(
                !storage
                    .save_final(&ticket, "later", "old consent caption", || true)
                    .unwrap()
            );
            let archived = storage.history(&persona, Some("voice")).unwrap();
            assert!(archived.archive_enabled);
            assert_eq!(archived.entries.len(), 1);
            assert_eq!(storage.clear(&persona).unwrap(), 1);
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
