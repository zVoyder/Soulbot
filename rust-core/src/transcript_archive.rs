//! Consent-scoped local archive. Feed only authenticated, finalized captions from a
//! trusted desktop or Discord adapter. Live captions never require or imply this opt-in.
use rusqlite::{params, Connection, OpenFlags};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;
use std::time::Duration;

const MAX_TEXT: usize = 8000;
const MAX_QUERY: usize = 512;
const MAX_RESULTS: usize = 200;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ArchiveSource {
    Desktop,
    Discord {
        guild_id: String,
        channel_id: String,
    },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveScope {
    pub persona_id: String,
    pub speaker_id: String,
    pub source: ArchiveSource,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalCaption {
    pub id: String,
    pub text: String,
    pub timestamp_ms: i64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveEntry {
    pub id: String,
    pub speaker_id: String,
    pub source: ArchiveSource,
    pub text: String,
    pub timestamp_ms: i64,
}
#[derive(Debug)]
pub enum ArchiveError {
    InvalidInput(&'static str),
    InvalidPath,
    Io(io::Error),
    Sqlite(rusqlite::Error),
}
impl fmt::Display for ArchiveError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) => out.write_str(message),
            Self::InvalidPath => {
                out.write_str("The transcript archive must use an absolute, local database path.")
            }
            Self::Io(_) => out.write_str("The local transcript archive file could not be opened."),
            Self::Sqlite(_) => {
                out.write_str("The local transcript archive database operation failed.")
            }
        }
    }
}
impl std::error::Error for ArchiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Sqlite(err) => Some(err),
            _ => None,
        }
    }
}
impl From<rusqlite::Error> for ArchiveError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}
impl From<io::Error> for ArchiveError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}
fn discord_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|b| b.is_ascii_digit())
        && value.parse::<u64>().is_ok_and(|id| id > 0)
}
fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(),Some(Component::Prefix(prefix))
            if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        true
    }
}
fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points include junctions.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}
fn prepare_path(path: &Path) -> Result<(), ArchiveError> {
    if !local_absolute(path) || path.file_name().is_none() {
        return Err(ArchiveError::InvalidPath);
    }
    let parent = path
        .parent()
        .ok_or(ArchiveError::InvalidPath)?
        .canonicalize()?;
    if !local_absolute(&parent) || !parent.is_dir() {
        return Err(ArchiveError::InvalidPath);
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => Ok(()),
        Ok(_) => Err(ArchiveError::InvalidPath),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(path)?;
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

struct Scope<'a> {
    persona: &'a str,
    route: i64,
    guild: &'a str,
    channel: &'a str,
    speaker: &'a str,
}
impl<'a> TryFrom<&'a ArchiveScope> for Scope<'a> {
    type Error = ArchiveError;
    fn try_from(value: &'a ArchiveScope) -> Result<Self, Self::Error> {
        if !safe_id(&value.persona_id) {
            return Err(ArchiveError::InvalidInput("Invalid archive character ID."));
        }
        let (route, guild, channel) = match &value.source {
            ArchiveSource::Desktop if safe_id(&value.speaker_id) => (0, "", ""),
            ArchiveSource::Discord {
                guild_id,
                channel_id,
            } if discord_id(guild_id)
                && discord_id(channel_id)
                && discord_id(&value.speaker_id) =>
            {
                (1, guild_id.as_str(), channel_id.as_str())
            }
            _ => {
                return Err(ArchiveError::InvalidInput(
                    "Invalid archive speaker or source identifiers.",
                ))
            }
        };
        Ok(Self {
            persona: &value.persona_id,
            route,
            guild,
            channel,
            speaker: &value.speaker_id,
        })
    }
}
fn validated_caption(caption: &FinalCaption) -> Result<&str, ArchiveError> {
    let text = caption.text.trim();
    if !safe_id(&caption.id)
        || caption.timestamp_ms < 0
        || text.is_empty()
        || text.len() > MAX_TEXT
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(ArchiveError::InvalidInput(
            "Invalid final caption ID, timestamp, or text.",
        ));
    }
    Ok(text)
}
fn literal_search(input: &str) -> Result<Option<String>, ArchiveError> {
    if input.len() > MAX_QUERY {
        return Err(ArchiveError::InvalidInput("Transcript search is too long."));
    }
    let tokens: Vec<_> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.len() > 16 {
        return Err(ArchiveError::InvalidInput(
            "Transcript search has too many terms.",
        ));
    }
    if tokens.is_empty() {
        return Ok(None);
    }
    // The FTS parser gets literal terms, not user-supplied FTS syntax or columns.
    Ok(Some(
        tokens
            .into_iter()
            .map(|token| format!("\"{token}\""))
            .collect::<Vec<_>>()
            .join(" AND "),
    ))
}

pub struct TranscriptArchive {
    db: Connection,
}
impl TranscriptArchive {
    /// Pass a path chosen by the trusted host in its private local app data directory.
    /// The caller should share this store behind a mutex or open it on a database worker.
    pub fn open(path: &Path) -> Result<Self, ArchiveError> {
        prepare_path(path)?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("
            PRAGMA journal_mode=DELETE;
            PRAGMA temp_store=MEMORY;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS transcript_opt_in (
                persona TEXT NOT NULL, route INTEGER NOT NULL, guild TEXT NOT NULL,
                channel TEXT NOT NULL, speaker TEXT NOT NULL,
                PRIMARY KEY(persona,route,guild,channel,speaker),
                CHECK((route=0 AND guild='' AND channel='') OR (route=1 AND guild<>'' AND channel<>''))
            ) STRICT;
            CREATE TABLE IF NOT EXISTS local_history_opt_out(
                persona TEXT NOT NULL, speaker TEXT NOT NULL, PRIMARY KEY(persona,speaker)
            ) STRICT;
            CREATE TABLE IF NOT EXISTS local_history_default_schema(
                version INTEGER PRIMARY KEY CHECK(version=1)
            ) STRICT;
            CREATE TABLE IF NOT EXISTS transcript_caption (
                row_id INTEGER PRIMARY KEY,
                persona TEXT NOT NULL, route INTEGER NOT NULL, guild TEXT NOT NULL,
                channel TEXT NOT NULL, speaker TEXT NOT NULL, caption_id TEXT NOT NULL,
                captured_ms INTEGER NOT NULL CHECK(captured_ms>=0), text TEXT NOT NULL,
                UNIQUE(persona,route,guild,channel,speaker,caption_id),
                CHECK((route=0 AND guild='' AND channel='') OR (route=1 AND guild<>'' AND channel<>''))
            ) STRICT;
            CREATE INDEX IF NOT EXISTS transcript_caption_scope_order ON transcript_caption
                (persona,route,guild,channel,speaker,captured_ms DESC,row_id DESC);
            CREATE VIRTUAL TABLE IF NOT EXISTS transcript_caption_fts USING fts5(
                text,content='transcript_caption',content_rowid='row_id',tokenize='unicode61 remove_diacritics 2'
            );
            CREATE TRIGGER IF NOT EXISTS transcript_caption_insert AFTER INSERT ON transcript_caption BEGIN
                INSERT INTO transcript_caption_fts(rowid,text) VALUES (NEW.row_id,NEW.text);
            END;
            CREATE TRIGGER IF NOT EXISTS transcript_caption_delete AFTER DELETE ON transcript_caption BEGIN
                INSERT INTO transcript_caption_fts(transcript_caption_fts,rowid,text) VALUES('delete',OLD.row_id,OLD.text);
            END;
            INSERT INTO transcript_caption_fts(transcript_caption_fts,rank) VALUES('secure-delete',1);
        ")?;
        // Preserve the original ASR verbatim if a later contextual display correction arrives.
        let has_original:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('transcript_caption') WHERE name='original_text')",[],|row|row.get(0))?;
        if !has_original{db.execute_batch("ALTER TABLE transcript_caption ADD COLUMN original_text TEXT;")?;}
        db.execute_batch("CREATE TRIGGER IF NOT EXISTS transcript_caption_update AFTER UPDATE OF text ON transcript_caption BEGIN
            INSERT INTO transcript_caption_fts(transcript_caption_fts,rowid,text) VALUES('delete',OLD.row_id,OLD.text);
            INSERT INTO transcript_caption_fts(rowid,text) VALUES(NEW.row_id,NEW.text);
        END;")?;
        Ok(Self { db })
    }

    /// This consent applies only to storage. Revocation will not stop a separately-approved live
    /// transcript, nor automatically erase previous captions. Delete or clear separately to erase them.
    pub fn set_consent(&self, scope: &ArchiveScope, enabled: bool) -> Result<(), ArchiveError> {
        let s = Scope::try_from(scope)?;
        let query = if enabled {
            "INSERT OR IGNORE INTO transcript_opt_in(persona,route,guild,channel,speaker) VALUES(?,?,?,?,?)"
        } else {
            "DELETE FROM transcript_opt_in WHERE persona=? AND route=? AND guild=? AND channel=? AND speaker=?"
        };
        let tx=self.db.unchecked_transaction()?;
        tx.execute(query,params![s.persona,s.route,s.guild,s.channel,s.speaker])?;
        if matches!(scope.source, ArchiveSource::Desktop) {
            let update=if enabled {
                "DELETE FROM local_history_opt_out WHERE persona=?1 AND speaker=?2"
            } else {
                "INSERT OR IGNORE INTO local_history_opt_out(persona,speaker) VALUES(?1,?2)"
            };
            tx.execute(update,params![s.persona,s.speaker])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// The old schema represented denial by deleting opt-in rows. Preserve
    /// absent consent for known profiles when upgrading an existing archive.
    /// Fresh archives pass no scopes and take the new desktop default.
    pub fn migrate_desktop_defaults(&self, old_scopes:&[ArchiveScope])->Result<(),ArchiveError>{
        let tx=self.db.unchecked_transaction()?;
        let first=tx.execute("INSERT OR IGNORE INTO local_history_default_schema(version) VALUES(1)", [])?!=0;
        if first {
            for scope in old_scopes {
                if !matches!(scope.source,ArchiveSource::Desktop){return Err(ArchiveError::InvalidInput("Expected a desktop history scope."));}
                let s=Scope::try_from(scope)?;
                tx.execute(
                    "INSERT OR IGNORE INTO local_history_opt_out(persona,speaker)
                     SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM transcript_opt_in
                       WHERE persona=?1 AND speaker=?2 AND route=0 AND guild='' AND channel='')",
                    params![s.persona,s.speaker],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// This default is only available to native local desktop scopes. The
    /// ordinary explicit opt-in API for Discord remains unchanged.
    pub fn desktop_default_enabled(&self, scope:&ArchiveScope)->Result<bool,ArchiveError>{
        if !matches!(scope.source,ArchiveSource::Desktop){return Err(ArchiveError::InvalidInput("Expected a desktop history scope."));}
        let s=Scope::try_from(scope)?;
        Ok(self.db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM local_history_opt_out WHERE persona=?1 AND speaker=?2)",
            params![s.persona,s.speaker],|row|row.get(0),
        )?)
    }
    pub fn establish_desktop_default(&self, scope:&ArchiveScope)->Result<bool,ArchiveError>{
        if !matches!(scope.source,ArchiveSource::Desktop){return Err(ArchiveError::InvalidInput("Expected a desktop history scope."));}
        let s=Scope::try_from(scope)?;
        self.db.execute(
            "INSERT OR IGNORE INTO transcript_opt_in(persona,route,guild,channel,speaker)
             SELECT ?1,0,'','',?2 WHERE NOT EXISTS(
               SELECT 1 FROM local_history_opt_out WHERE persona=?1 AND speaker=?2)",
            params![s.persona,s.speaker],
        )?;
        self.has_consent(scope)
    }

    pub fn has_consent(&self, scope: &ArchiveScope) -> Result<bool, ArchiveError> {
        let s = Scope::try_from(scope)?;
        let allowed=self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM transcript_opt_in WHERE persona=? AND route=? AND guild=? AND channel=? AND speaker=?)",
            params![s.persona,s.route,s.guild,s.channel,s.speaker],|r|r.get::<_,bool>(0))?;
        Ok(allowed)
    }
    /// Consent lookup and insertion are one atomic SQL statement. Duplicate final events are ignored
    /// within their archive scope instead of replacing existing archived text.
    pub fn archive_final(
        &self,
        scope: &ArchiveScope,
        caption: &FinalCaption,
    ) -> Result<bool, ArchiveError> {
        let s = Scope::try_from(scope)?;
        let text = validated_caption(caption)?;
        let changed=self.db.execute("
            INSERT INTO transcript_caption(persona,route,guild,channel,speaker,caption_id,captured_ms,text)
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8
            WHERE EXISTS(SELECT 1 FROM transcript_opt_in WHERE persona=?1 AND route=?2 AND guild=?3 AND channel=?4 AND speaker=?5)
            ON CONFLICT(persona,route,guild,channel,speaker,caption_id) DO NOTHING
        ",params![s.persona,s.route,s.guild,s.channel,s.speaker,&caption.id,caption.timestamp_ms,text])?;
        Ok(changed == 1)
    }
    /// Update only the exact existing, consented caption, once. Never resurrect a removed row.
    pub fn revise_final(&self,scope:&ArchiveScope,id:&str,original:&str,corrected:&str)->Result<bool,ArchiveError>{
        let s=Scope::try_from(scope)?;
        let caption=FinalCaption{id:id.into(),text:corrected.into(),timestamp_ms:0};
        let corrected=validated_caption(&caption)?;
        if original.trim()==corrected{return Ok(false);}
        let changed=self.db.execute("UPDATE transcript_caption SET original_text=text,text=?8
            WHERE persona=?1 AND route=?2 AND guild=?3 AND channel=?4 AND speaker=?5 AND caption_id=?6
            AND text=?7 AND original_text IS NULL
            AND EXISTS(SELECT 1 FROM transcript_opt_in WHERE persona=?1 AND route=?2 AND guild=?3 AND channel=?4 AND speaker=?5)",
            params![s.persona,s.route,s.guild,s.channel,s.speaker,id,original.trim(),corrected])?;
        Ok(changed==1)
    }
    pub fn list(
        &self,
        scope: &ArchiveScope,
        limit: usize,
    ) -> Result<Vec<ArchiveEntry>, ArchiveError> {
        let s = Scope::try_from(scope)?;
        let mut stmt = self.db.prepare(
            "SELECT caption_id,captured_ms,text FROM transcript_caption
            WHERE persona=? AND route=? AND guild=? AND channel=? AND speaker=?
            ORDER BY captured_ms DESC,row_id DESC LIMIT ?",
        )?;
        let rows = stmt.query_map(
            params![
                s.persona,
                s.route,
                s.guild,
                s.channel,
                s.speaker,
                limit.min(MAX_RESULTS) as i64
            ],
            |row| entry(scope, row),
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
    pub fn search(
        &self,
        scope: &ArchiveScope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ArchiveEntry>, ArchiveError> {
        let s = Scope::try_from(scope)?;
        let Some(query) = literal_search(query)? else {
            return Ok(Vec::new());
        };
        let mut stmt=self.db.prepare("SELECT c.caption_id,c.captured_ms,c.text FROM transcript_caption_fts
            JOIN transcript_caption c ON c.row_id=transcript_caption_fts.rowid
            WHERE transcript_caption_fts MATCH ? AND c.persona=? AND c.route=? AND c.guild=? AND c.channel=? AND c.speaker=?
            ORDER BY c.captured_ms DESC,c.row_id DESC LIMIT ?")?;
        let rows = stmt.query_map(
            params![
                query,
                s.persona,
                s.route,
                s.guild,
                s.channel,
                s.speaker,
                limit.min(MAX_RESULTS) as i64
            ],
            |row| entry(scope, row),
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
    pub fn delete(&self, scope: &ArchiveScope, id: &str) -> Result<bool, ArchiveError> {
        if !safe_id(id) {
            return Err(ArchiveError::InvalidInput("Invalid archived caption ID."));
        }
        let s = Scope::try_from(scope)?;
        let rows=self.db.execute("DELETE FROM transcript_caption WHERE persona=? AND route=? AND guild=? AND channel=? AND speaker=? AND caption_id=?",
            params![s.persona,s.route,s.guild,s.channel,s.speaker,id])?;
        Ok(rows == 1)
    }
    /// Revoke and erase this authenticated Discord account's local
    /// transcript archive in one guild only, across room/persona changes.
    pub fn clear_discord_account(&self,guild:&str,speaker:&str)->Result<usize,ArchiveError>{
        if !discord_id(guild)||!discord_id(speaker){return Err(ArchiveError::InvalidInput("Invalid Discord archive scope."));}
        let tx=self.db.unchecked_transaction()?;
        tx.execute("DELETE FROM transcript_opt_in WHERE route=1 AND guild=?1 AND speaker=?2",params![guild,speaker])?;
        let n=tx.execute("DELETE FROM transcript_caption WHERE route=1 AND guild=?1 AND speaker=?2",params![guild,speaker])?;
        tx.commit()?;Ok(n)
    }
    pub fn clear(&self, scope: &ArchiveScope) -> Result<usize, ArchiveError> {
        let s = Scope::try_from(scope)?;
        Ok(self.db.execute("DELETE FROM transcript_caption WHERE persona=? AND route=? AND guild=? AND channel=? AND speaker=?",
            params![s.persona,s.route,s.guild,s.channel,s.speaker])?)
    }
}

fn entry(scope: &ArchiveScope, row: &rusqlite::Row<'_>) -> rusqlite::Result<ArchiveEntry> {
    Ok(ArchiveEntry {
        id: row.get(0)?,
        timestamp_ms: row.get(1)?,
        text: row.get(2)?,
        speaker_id: scope.speaker_id.clone(),
        source: scope.source.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "soulbot-archive-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn archive_path(&self) -> PathBuf {
            self.0.join("transcripts.sqlite3")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn discord(guild: &str, channel: &str, speaker: &str, persona: &str) -> ArchiveScope {
        ArchiveScope {
            persona_id: persona.into(),
            speaker_id: speaker.into(),
            source: ArchiveSource::Discord {
                guild_id: guild.into(),
                channel_id: channel.into(),
            },
        }
    }
    fn desktop(owner: &str, persona: &str) -> ArchiveScope {
        ArchiveScope {
            persona_id: persona.into(),
            speaker_id: owner.into(),
            source: ArchiveSource::Desktop,
        }
    }
    fn caption(id: &str, text: &str, ms: i64) -> FinalCaption {
        FinalCaption {
            id: id.into(),
            text: text.into(),
            timestamp_ms: ms,
        }
    }
    #[test]
    fn correction_preserves_original_search_and_consent(){
        let fixture=Fixture::new();let archive=TranscriptArchive::open(&fixture.archive_path()).unwrap();
        let scope=desktop("owner","persona");archive.establish_desktop_default(&scope).unwrap();
        assert!(archive.archive_final(&scope,&caption("turn-one","parlami di uor uick",1)).unwrap());
        assert!(!archive.revise_final(&scope,"turn-one","wrong original","parlami di Warwick").unwrap());
        assert!(archive.revise_final(&scope,"turn-one","parlami di uor uick","Parlami di Warwick.").unwrap());
        assert_eq!(archive.list(&scope,1).unwrap()[0].text,"Parlami di Warwick.");
        assert_eq!(archive.search(&scope,"Warwick",10).unwrap().len(),1);
        assert!(archive.search(&scope,"uor",10).unwrap().is_empty());
        let original:String=archive.db.query_row("SELECT original_text FROM transcript_caption WHERE caption_id='turn-one'",[],|row|row.get(0)).unwrap();
        assert_eq!(original,"parlami di uor uick");
        assert!(!archive.revise_final(&scope,"turn-one","Parlami di Warwick.","Other").unwrap());
        archive.clear(&scope).unwrap();
        assert!(!archive.revise_final(&scope,"turn-one","parlami di uor uick","Parlami di Warwick.").unwrap());
    }
    #[test]
    fn discord_erase_is_account_and_guild_scoped(){
        let fixture=Fixture::new();let archive=TranscriptArchive::open(&fixture.archive_path()).unwrap();
        let scopes=[discord("10","100","3","one"),discord("10","101","3","two"),
            discord("11","101","3","two"),discord("10","101","4","two"),desktop("3","one")];
        for scope in &scopes{archive.set_consent(scope,true).unwrap();assert!(archive.archive_final(scope,&caption("entry","authorized only",1)).unwrap());}
        assert_eq!(archive.clear_discord_account("10","3").unwrap(),2);
        for scope in &scopes[..2]{assert!(!archive.has_consent(scope).unwrap());assert!(archive.list(scope,20).unwrap().is_empty());}
        for scope in &scopes[2..]{assert!(archive.has_consent(scope).unwrap());assert_eq!(archive.list(scope,20).unwrap().len(),1);}
    }
    #[test]
    fn archive_is_opt_in_persistent_duplicate_safe_and_revocation_stops_future_writes() {
        let f = Fixture::new();
        let path = f.archive_path();
        let s = desktop("windows-owner", "nerea");
        {
            let a = TranscriptArchive::open(&path).unwrap();
            assert!(!a.has_consent(&s).unwrap());
            assert!(!a
                .archive_final(&s, &caption("one", "not archived", 1))
                .unwrap());
            a.set_consent(&s, true).unwrap();
            assert!(a.has_consent(&s).unwrap());
            assert!(a
                .archive_final(&s, &caption("one", "first final text", 1))
                .unwrap());
            assert!(!a
                .archive_final(&s, &caption("one", "must not replace final", 2))
                .unwrap());
        }
        let a = TranscriptArchive::open(&path).unwrap();
        assert!(a.has_consent(&s).unwrap());
        assert_eq!(a.list(&s, 2).unwrap()[0].text, "first final text");
        a.set_consent(&s, false).unwrap();
        assert!(!a
            .archive_final(&s, &caption("two", "must not record", 3))
            .unwrap());
        assert_eq!(a.list(&s, 2).unwrap().len(), 1);
    }
    #[test]
    fn exact_character_source_channel_guild_and_speaker_boundaries_are_enforced() {
        let f = Fixture::new();
        let a = TranscriptArchive::open(&f.archive_path()).unwrap();
        let scopes = [
            discord("101", "202", "303", "nerea"),
            discord("101", "203", "303", "nerea"),
            discord("102", "202", "303", "nerea"),
            discord("101", "202", "304", "nerea"),
            discord("101", "202", "303", "orun"),
            desktop("303", "nerea"),
        ];
        a.set_consent(&scopes[0], true).unwrap();
        assert!(a
            .archive_final(&scopes[0], &caption("same-id", "scoped secret", 1))
            .unwrap());
        for s in &scopes[1..] {
            assert!(!a.has_consent(s).unwrap());
            assert!(!a
                .archive_final(s, &caption("same-id", "scoped secret", 1))
                .unwrap());
            assert!(a.search(s, "secret", 50).unwrap().is_empty());
            assert!(!a.delete(s, "same-id").unwrap());
            assert_eq!(a.clear(s).unwrap(), 0);
            assert!(a.list(s, 50).unwrap().is_empty());
        }
        let archived = a.search(&scopes[0], "secret", 50).unwrap();
        assert_eq!(archived[0].speaker_id, "303");
        assert_eq!(archived[0].source, scopes[0].source);
        assert!(a.has_consent(&scopes[0]).unwrap());
    }
    #[test]
    fn search_is_literal_and_deleting_caption_removes_fts_hits_even_after_reopen() {
        let f = Fixture::new();
        let path = f.archive_path();
        let s = desktop("windows-owner", "nerea");
        {
            let a = TranscriptArchive::open(&path).unwrap();
            a.set_consent(&s, true).unwrap();
            assert!(a
                .archive_final(&s, &caption("first", "Qui c’è un caffè freddo", 10))
                .unwrap());
            assert!(a
                .archive_final(&s, &caption("second", "Caffè e tè", 15))
                .unwrap());
            assert_eq!(
                a.search(&s, "CAFFE", 2)
                    .unwrap()
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>(),
                ["second", "first"]
            );
            assert!(a.search(&s, "caffè OR impossible", 2).unwrap().is_empty());
            assert!(a.search(&s, "' ); * : {", 2).unwrap().is_empty());
            assert!(a.delete(&s, "first").unwrap());
            assert!(a.search(&s, "freddo", 2).unwrap().is_empty());
            assert_eq!(a.clear(&s).unwrap(), 1);
        }
        let w = TranscriptArchive::open(&path).unwrap();
        assert!(w.search(&s, "caffe", 2).unwrap().is_empty());
        assert!(w.list(&s, 200).unwrap().is_empty());
        assert!(w.has_consent(&s).unwrap());
    }
    #[test]
    fn unsafe_scope_bad_captions_and_non_absolute_database_paths_fail() {
        let f = Fixture::new();
        let a = TranscriptArchive::open(&f.archive_path()).unwrap();
        let invalid = discord("bad-guild", "2", "3", "nerea");
        assert!(matches!(
            a.set_consent(&invalid, true),
            Err(ArchiveError::InvalidInput(_))
        ));
        let valid = desktop("owner", "nerea");
        a.set_consent(&valid, true).unwrap();
        assert!(matches!(
            a.archive_final(&valid, &caption("file", "", 1)),
            Err(ArchiveError::InvalidInput(_))
        ));
        assert!(matches!(
            a.archive_final(&valid, &caption("../../id", "hi", 1)),
            Err(ArchiveError::InvalidInput(_))
        ));
        assert!(matches!(
            a.archive_final(&valid, &caption("id", "contains\0bad", 1)),
            Err(ArchiveError::InvalidInput(_))
        ));
        assert!(matches!(
            a.search(&valid, &"a".repeat(513), 5),
            Err(ArchiveError::InvalidInput(_))
        ));
        assert!(matches!(
            TranscriptArchive::open(Path::new("relative.db")),
            Err(ArchiveError::InvalidPath)
        ));
    }
    #[test]
    fn desktop_defaults_preserve_legacy_opt_out_and_never_approve_discord() {
        let f=Fixture::new();
        let db=TranscriptArchive::open(&f.archive_path()).unwrap();
        let scope=|id:&str|ArchiveScope{persona_id:id.into(),speaker_id:"desktop-owner".into(),source:ArchiveSource::Desktop};
        let allowed=scope("allowed");
        let denied=scope("denied");
        let fresh=scope("fresh");
        let discord=ArchiveScope{persona_id:"fresh".into(),speaker_id:"7".into(),
            source:ArchiveSource::Discord{guild_id:"8".into(),channel_id:"9".into()}};
        db.set_consent(&allowed,true).unwrap();
        db.migrate_desktop_defaults(&[allowed.clone(),denied.clone()]).unwrap();
        assert!(db.establish_desktop_default(&allowed).unwrap());
        assert!(!db.desktop_default_enabled(&denied).unwrap());
        assert!(!db.establish_desktop_default(&denied).unwrap());
        assert!(db.desktop_default_enabled(&fresh).unwrap());
        assert!(db.establish_desktop_default(&fresh).unwrap());
        assert!(!db.has_consent(&discord).unwrap());
        assert!(db.establish_desktop_default(&discord).is_err());
        db.set_consent(&fresh,false).unwrap();
        drop(db);
        let reopened=TranscriptArchive::open(&f.archive_path()).unwrap();
        reopened.migrate_desktop_defaults(&[allowed,denied,fresh.clone()]).unwrap();
        assert!(!reopened.establish_desktop_default(&fresh).unwrap());
        reopened.set_consent(&fresh,true).unwrap();
        assert!(reopened.establish_desktop_default(&fresh).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_a_sqlite_file_symbolic_link() {
        let f = Fixture::new();
        let existing = f.0.join("existing");
        fs::write(&existing, b"not touched").unwrap();
        std::os::unix::fs::symlink(&existing, f.archive_path()).unwrap();
        assert!(matches!(
            TranscriptArchive::open(&f.archive_path()),
            Err(ArchiveError::InvalidPath)
        ));
        assert_eq!(fs::read(existing).unwrap(), b"not touched");
    }
}
