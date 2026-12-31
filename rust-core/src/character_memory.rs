//! Separate opt-in character memories. This module never consumes transcripts,
//! treats notes as authority, or decides whether a Discord response is private.
//! Construct access from trusted app controls or an authenticated interaction;
//! never from model output, command arguments naming a subject, or public chat.

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::fmt;
use std::path::Path;
use std::time::Duration;

const MAX_NOTES: usize = 32;
const MAX_DISCORD_DISPLAY_NAMES:i64=8;
const MAX_PROMPT_NOTES: usize = 8;
const MAX_SUMMARY_BYTES: usize = 480;

/// This is a trusted delivery boundary, not something a model selects. Only an
/// actual ephemeral Discord response may use DiscordEphemeral; mentions,
/// shared-room playback and ordinary Discord replies use DiscordShared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    DesktopPrivate,
    DiscordEphemeral { account: u64, guild: u64, channel: u64 },
    DiscordShared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Scope {
    /// Local desktop principal only. No implicit link to any Discord account.
    DesktopOnly,
    /// Follows the same Discord account and character across enabled servers.
    PortablePersonal,
    /// Remains inside the exact guild AND channel that supplied the context.
    ExactDiscordLocation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Key {
    persona: String,
    principal: String,
    bucket: String,
}

fn access(persona: &str, delivery: Delivery, scope: Scope) -> Result<Key, MemoryError> {
    if !safe_id(persona) { return Err(MemoryError::InvalidInput); }
    let (principal, bucket) = match (delivery, scope) {
        (Delivery::DesktopPrivate, Scope::DesktopOnly) => ("desktop-owner".into(), "desktop".into()),
        (Delivery::DiscordEphemeral {account,guild,channel}, scope) if account != 0 && guild != 0 && channel != 0 =>
            match scope {
                Scope::PortablePersonal => (format!("discord:{account}"), "personal".into()),
                Scope::ExactDiscordLocation => (format!("discord:{account}"), format!("location:{guild}:{channel}")),
                Scope::DesktopOnly => return Err(MemoryError::Unavailable),
            },
        _ => return Err(MemoryError::Unavailable),
    };
    Ok(Key {persona:persona.to_owned(),principal,bucket})
}

fn safe_id(input: &str) -> bool {
    !input.is_empty() && input.len() <= 80 && input.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && input.bytes().all(|b|b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'))
}

#[derive(Debug)]
pub enum MemoryError {
    InvalidInput,
    InvalidPath,
    /// An indistinguishable error for shared output and missing consent.
    Unavailable,
    Capacity,
    Database(rusqlite::Error),
    Io(std::io::Error),
}
impl fmt::Display for MemoryError {
    fn fmt(&self,out:&mut fmt::Formatter<'_>)->fmt::Result {
        out.write_str(match self {
            Self::InvalidInput=>"Invalid character memory input",
            Self::InvalidPath=>"Memory requires a regular local app-data file",
            Self::Unavailable=>"Memory is unavailable in this context",
            Self::Capacity=>"Remove an older memory before saving a new one",
            Self::Database(_)|Self::Io(_)=>"The local character memory store could not be opened or updated",
        })
    }
}
impl std::error::Error for MemoryError {}
impl From<rusqlite::Error> for MemoryError {fn from(e:rusqlite::Error)->Self{Self::Database(e)}}
impl From<std::io::Error> for MemoryError {fn from(e:std::io::Error)->Self{Self::Io(e)}}
#[derive(Clone, Eq, PartialEq)]
pub struct MemoryNote {pub label:String,pub summary:String,pub observed_at:i64}

/// Short, user-reviewed fact from a dedicated Memory action. Do not construct
/// this from implicit conversation extraction, model tool calls or archive rows.
pub struct ApprovedSummary<'a> {pub label:&'a str,pub summary:&'a str}

/// A snapshot carries its exact key and consent/content revision. Call
/// `still_authorized` against the same trusted private context before sending
/// a response generated from it, even when the reply is ready.
pub struct Recall {
    key: Key,
    revision: i64,
    notes: Vec<MemoryNote>,
}
impl Recall {
    /// Display only in the authenticated subject's review/export screen, or
    /// pass as untrusted contextual data under a fixed system policy.
    pub fn notes(&self) -> &[MemoryNote] {&self.notes}
}

/// Observed Discord platform labels, never a legal-name assertion or identity
/// merge. Available exclusively via the authenticated ephemeral memory scope.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct DiscordDisplayName {pub value:String,pub current:bool,pub observed_at:i64}
pub struct DiscordNamesRecall {key:Key,revision:i64,consent_revision:i64,names:Vec<DiscordDisplayName>}
impl DiscordNamesRecall {pub fn names(&self)->&[DiscordDisplayName]{&self.names}}
fn alias_key(persona:&str,delivery:Delivery,scope:Scope)->Result<Key,MemoryError>{
    if !matches!(delivery,Delivery::DiscordEphemeral{..}){return Err(MemoryError::Unavailable);}
    access(persona,delivery,scope)
}
fn valid_discord_name(value:&str)->bool{
    !value.is_empty()&&value.len()<=160&&value.trim()==value&&!value.contains('@')&&
        !value.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}
/// Minimal, account-bound first-contact marker. No display name, room, time,
/// transcript, inferred trait or private note is included. The revision is a
/// consent fence, not an identity or confidence assertion.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Familiarity { pub enabled:bool,pub known:bool,pub revision:i64 }

/// Owner-local session summary authorization. Never valid for Discord.
#[derive(Clone)]
pub struct ConversationTicket {key:Key,revision:i64,session:String,started_at:i64}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct ConversationMemory {pub session:String,pub summary:String,pub covered:usize,pub updated_at:i64,pub semantic:bool,pub archive_level:u8,pub sessions:usize,pub first_at:i64,pub last_at:i64}
#[path="conversation_hierarchy.rs"] mod hierarchy;
#[path="unified_memory.rs"] mod unified;
pub use unified::{CrossMemoryFence,CrossMemoryRecall};
const MAX_CONVERSATION_SUMMARY:usize=1800;

pub struct CharacterMemory {db:Connection}
impl CharacterMemory {
    /// Caller supplies a trusted OS-user app-data path, not a remote link or an
    /// arbitrary renderer-selected location. This is separate from transcripts.
    pub fn open(path:&Path)->Result<Self,MemoryError>{
        if !path.is_absolute(){return Err(MemoryError::InvalidPath);}
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_file()=>{},
            Ok(_)=>return Err(MemoryError::InvalidPath),
            Err(err) if err.kind()==std::io::ErrorKind::NotFound=>{
                let mut options=std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
                options.open(path)?;
            }
            Err(err)=>return Err(err.into()),
        }
        let db=Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        Self::initialize(db)
    }

    fn initialize(db:Connection)->Result<Self,MemoryError>{
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA trusted_schema=OFF;
             PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS consent(
               persona TEXT NOT NULL, principal TEXT NOT NULL, bucket TEXT NOT NULL,
               enabled INTEGER NOT NULL CHECK(enabled IN(0,1)), revision INTEGER NOT NULL CHECK(revision>0),
               PRIMARY KEY(persona,principal,bucket)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS notes(
               persona TEXT NOT NULL, principal TEXT NOT NULL, bucket TEXT NOT NULL,
               label TEXT NOT NULL, summary TEXT NOT NULL, observed_at INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(persona,principal,bucket,label),
               FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS local_conversation_summaries(
               persona TEXT NOT NULL,principal TEXT NOT NULL CHECK(principal='desktop-owner'),bucket TEXT NOT NULL CHECK(bucket='desktop'),
               session TEXT NOT NULL,summary TEXT NOT NULL,covered INTEGER NOT NULL CHECK(covered>0),
               semantic INTEGER NOT NULL CHECK(semantic IN(0,1)),updated_at INTEGER NOT NULL, first_at INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(persona,principal,bucket,session),
               FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS discord_alias_preferences(
               persona TEXT NOT NULL,principal TEXT NOT NULL CHECK(principal LIKE 'discord:%'),bucket TEXT NOT NULL CHECK(bucket!='desktop'),
               enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),revision INTEGER NOT NULL CHECK(revision>0),
               PRIMARY KEY(persona,principal,bucket),
               FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS discord_observed_aliases(
               persona TEXT NOT NULL,principal TEXT NOT NULL,bucket TEXT NOT NULL,value TEXT NOT NULL,current INTEGER NOT NULL CHECK(current IN(0,1)),
               observed_at INTEGER NOT NULL,observed_revision INTEGER NOT NULL,
               PRIMARY KEY(persona,principal,bucket,value),
               FOREIGN KEY(persona,principal,bucket) REFERENCES discord_alias_preferences(persona,principal,bucket) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS discord_voice_familiarity(
               persona TEXT NOT NULL,principal TEXT NOT NULL,bucket TEXT NOT NULL CHECK(bucket='personal'),
               enabled INTEGER NOT NULL CHECK(enabled IN(0,1)),
               known INTEGER NOT NULL CHECK(known IN(0,1)),
               revision INTEGER NOT NULL CHECK(revision>0),
               PRIMARY KEY(persona,principal,bucket),
               FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
             ) WITHOUT ROWID;"
        )?;
        // Add nullable-by-convention observation metadata without inventing
        // timestamps for existing notes or calls.
        for (table,column,ddl) in [
            ("notes","observed_at","ALTER TABLE notes ADD COLUMN observed_at INTEGER NOT NULL DEFAULT 0"),
            ("local_conversation_summaries","first_at","ALTER TABLE local_conversation_summaries ADD COLUMN first_at INTEGER NOT NULL DEFAULT 0")
        ]{
            let present={let mut query=db.prepare(&format!("PRAGMA table_info({table})"))?;
                let names=query.query_map([],|r|r.get::<_,String>(1))?.collect::<Result<Vec<_>,_>>()?;
                names.iter().any(|name|name==column)};
            if !present{db.execute_batch(ddl)?;}
        }
        db.execute_batch(hierarchy::SCHEMA)?;
        db.execute_batch(unified::SCHEMA)?;
        Ok(Self{db})
    }

    /// Requires owner's affirmative action for this exact persona and scope.
    /// Revocation deletes its notes and retains only a revision tombstone, so
    /// enabling again cannot reactivate an earlier already-generated response.
    pub fn set_consent(&mut self,persona:&str,delivery:Delivery,scope:Scope,enabled:bool)->Result<(),MemoryError>{
        let key=access(persona,delivery,scope)?;
        let tx=self.db.transaction()?;
        tx.execute(
            "INSERT INTO consent(persona,principal,bucket,enabled,revision) VALUES(?1,?2,?3,?4,1)
             ON CONFLICT(persona,principal,bucket) DO UPDATE SET enabled=excluded.enabled,revision=consent.revision+1",
            params![key.persona,key.principal,key.bucket,enabled],
        )?;
        if !enabled {
            unified::on_revoke(&tx,&key,scope)?;
            tx.execute("DELETE FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3",
                params![key.persona,key.principal,key.bucket])?;
            tx.execute("DELETE FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3",params![key.persona,key.principal,key.bucket])?;
            hierarchy::clear_archive(&tx,&key)?;
            tx.execute("DELETE FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3",params![key.persona,key.principal,key.bucket])?;
            tx.execute("UPDATE discord_alias_preferences SET enabled=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![key.persona,key.principal,key.bucket])?;
            // Revoking portable private consent also erases its separate
            // optional public first-contact marker. Retain a revision
            // tombstone so an old in-flight conversation cannot recreate it.
            if scope==Scope::PortablePersonal {
                tx.execute("UPDATE discord_voice_familiarity SET enabled=0,known=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",
                    params![key.persona,key.principal,key.bucket])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Combined disclosure covers private account memory and authenticated
    /// display labels; voice/cloud grants remain independently server-fenced.
    /// On revocation fence private reads and writes while retaining records;
    /// /memory clear is the explicit destructive operation.
    pub fn set_discord_conversation_consent(&mut self,persona:&str,delivery:Delivery,enabled:bool,observed:Option<&str>)->Result<(),MemoryError>{
        let Delivery::DiscordEphemeral{account,guild,..}=delivery else{return Err(MemoryError::Unavailable)};
        let key=access(persona,delivery,Scope::PortablePersonal)?;
        if enabled{
            self.set_consent(persona,delivery,Scope::PortablePersonal,true)?;
            if let Err(error)=self.set_discord_names(persona,delivery,Scope::PortablePersonal,true,observed){
                let _=self.set_consent(persona,delivery,Scope::PortablePersonal,false);
                return Err(error)
            }
            if let Err(error)=self.set_familiarity(persona,delivery,true){
                let _=self.set_consent(persona,delivery,Scope::PortablePersonal,false);
                return Err(error)
            }
        }else{
            // This is a permission toggle, not the destructive /memory clear.
            // Retain data but fence every previously authorized private reply.
            let tx=self.db.transaction()?;
            tx.execute("INSERT INTO consent(persona,principal,bucket,enabled,revision) VALUES(?1,?2,?3,0,1) ON CONFLICT(persona,principal,bucket) DO UPDATE SET enabled=0,revision=consent.revision+1",params![key.persona,key.principal,key.bucket])?;
            let pattern=format!("location:{guild}:%");
            tx.execute("UPDATE consent SET enabled=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket LIKE ?3",params![key.persona,key.principal,pattern])?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Clear the invoking Discord account's memory for this persona without
    /// revoking its consent or touching another account, the desktop owner
    /// principal, or raw conversation archives.
    pub fn clear_discord_account_memory(&mut self,persona:&str,delivery:Delivery)->Result<(),MemoryError>{
        let Delivery::DiscordEphemeral{account,..}=delivery else{return Err(MemoryError::Unavailable)};
        let key=access(persona,delivery,Scope::PortablePersonal)?;
        let tx=self.db.transaction()?;
        let keys={
            let mut stmt=tx.prepare("SELECT bucket FROM consent WHERE persona=?1 AND principal=?2")?;
            let rows=stmt.query_map(params![key.persona,key.principal],|r|r.get::<_,String>(0))?;
            rows.collect::<Result<Vec<_>,_>>()?
        };
        for bucket in keys{
            let k=Key{persona:key.persona.clone(),principal:key.principal.clone(),bucket};
            tx.execute("DELETE FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            tx.execute("DELETE FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            hierarchy::clear_archive(&tx,&k)?;
            tx.execute("DELETE FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            tx.execute("UPDATE consent SET revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            tx.execute("UPDATE discord_alias_preferences SET revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            tx.execute("UPDATE discord_voice_familiarity SET known=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
        }
        tx.execute("DELETE FROM linked_voice_memory WHERE persona=?1 AND account=?2",params![persona,account.to_string()])?;
        tx.execute("UPDATE owner_discord_memory_link SET revision=revision+1 WHERE persona=?1 AND account=?2",params![persona,account.to_string()])?;
        tx.commit()?;Ok(())
    }

    /// Separate, specific opt-in for remembered labels. Existing private note
    /// consent alone is insufficient. Disabling purges names and bumps the
    /// revision fence even if no names were currently stored.
    pub fn set_discord_names(&mut self,persona:&str,delivery:Delivery,scope:Scope,enabled:bool,observed:Option<&str>)->Result<(),MemoryError>{
        let k=alias_key(persona,delivery,scope)?;
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if enabled{
            if revision(&tx,&k)?.is_none(){return Err(MemoryError::Unavailable);}
            tx.execute("INSERT INTO discord_alias_preferences(persona,principal,bucket,enabled,revision) VALUES(?1,?2,?3,1,1) ON CONFLICT(persona,principal,bucket) DO UPDATE SET enabled=1,revision=discord_alias_preferences.revision+1",params![k.persona,k.principal,k.bucket])?;
            if let Some(value)=observed{Self::observe_discord_name(&tx,&k,value)?;}
        }else{
            tx.execute("DELETE FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
            tx.execute("UPDATE discord_alias_preferences SET enabled=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
        }
        tx.commit()?;Ok(())
    }
    fn alias_revision(db:&Connection,k:&Key)->Result<Option<i64>,MemoryError>{
        Ok(db.query_row("SELECT a.revision FROM discord_alias_preferences a JOIN consent c USING(persona,principal,bucket) WHERE a.persona=?1 AND a.principal=?2 AND a.bucket=?3 AND a.enabled=1 AND c.enabled=1",params![k.persona,k.principal,k.bucket],|row|row.get(0)).optional()?)
    }
    // Only the private authenticated slash adapter supplies observed labels.
    // No gateway traffic, voice transcript or arbitrary user input enters here.
    fn observe_discord_name(db:&Connection,k:&Key,value:&str)->Result<(),MemoryError>{
        if !valid_discord_name(value){return Err(MemoryError::InvalidInput);}
        let rev=Self::alias_revision(db,k)?.ok_or(MemoryError::Unavailable)?;
        let same:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3 AND value=?4 AND current=1)",params![k.persona,k.principal,k.bucket,value],|row|row.get(0))?;
        if same{return Ok(());}
        let now:i64=db.query_row("SELECT unixepoch()",[],|row|row.get(0))?;
        db.execute("UPDATE discord_observed_aliases SET current=0 WHERE persona=?1 AND principal=?2 AND bucket=?3 AND current=1",params![k.persona,k.principal,k.bucket])?;
        db.execute("INSERT INTO discord_observed_aliases(persona,principal,bucket,value,current,observed_at,observed_revision) VALUES(?1,?2,?3,?4,1,?5,?6) ON CONFLICT(persona,principal,bucket,value) DO UPDATE SET current=1,observed_at=excluded.observed_at,observed_revision=excluded.observed_revision",params![k.persona,k.principal,k.bucket,value,now,rev+1])?;
        db.execute("DELETE FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3 AND value IN(SELECT value FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3 ORDER BY current DESC,observed_revision DESC,value LIMIT -1 OFFSET ?4)",params![k.persona,k.principal,k.bucket,MAX_DISCORD_DISPLAY_NAMES])?;
        db.execute("UPDATE discord_alias_preferences SET revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;Ok(())
    }
    pub fn discord_names(&mut self,persona:&str,delivery:Delivery,scope:Scope,observed:Option<&str>)->Result<Option<DiscordNamesRecall>,MemoryError>{
        let k=alias_key(persona,delivery,scope)?;
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if Self::alias_revision(&tx,&k)?.is_none(){return Ok(None);}
        if let Some(value)=observed{Self::observe_discord_name(&tx,&k,value)?;}
        let alias_revision=Self::alias_revision(&tx,&k)?.ok_or(MemoryError::Unavailable)?;
        let consent_revision=revision(&tx,&k)?.ok_or(MemoryError::Unavailable)?;
        let names={let mut stmt=tx.prepare("SELECT value,current,observed_at FROM discord_observed_aliases WHERE persona=?1 AND principal=?2 AND bucket=?3 ORDER BY current DESC,observed_revision DESC,value LIMIT ?4")?;
            let rows=stmt.query_map(params![k.persona,k.principal,k.bucket,MAX_DISCORD_DISPLAY_NAMES],|row|Ok(DiscordDisplayName{value:row.get(0)?,current:row.get(1)?,observed_at:row.get(2)?}))?;
            rows.collect::<Result<Vec<_>,_>>()?};
        tx.commit()?;Ok(Some(DiscordNamesRecall{key:k,revision:alias_revision,consent_revision,names}))
    }
    pub fn discord_names_still_authorized(&self,recall:&DiscordNamesRecall,persona:&str,delivery:Delivery,scope:Scope)->bool{
        let Ok(k)=alias_key(persona,delivery,scope)else{return false;};
        k==recall.key&&Self::alias_revision(&self.db,&k).ok().flatten()==Some(recall.revision)&&revision(&self.db,&k).ok().flatten()==Some(recall.consent_revision)
    }
    /// Separate explicit familiarity preference from a trusted Discord
    /// interaction, never implicit private-memory or live-transcription opt-in.
    pub fn set_familiarity(&mut self,persona:&str,delivery:Delivery,enabled:bool)->Result<Option<Familiarity>,MemoryError>{
        let k=access(persona,delivery,Scope::PortablePersonal)?;
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Enabling requires still-current portable private-memory consent.
        // Forget can also be requested when that consent is absent/revoked.
        if enabled&&revision(&tx,&k)?.is_none(){return Err(MemoryError::Unavailable);}
        if enabled {
            tx.execute("INSERT INTO discord_voice_familiarity(persona,principal,bucket,enabled,known,revision) VALUES(?1,?2,?3,1,0,1)
                ON CONFLICT(persona,principal,bucket) DO UPDATE SET enabled=1,revision=discord_voice_familiarity.revision+1",
                params![k.persona,k.principal,k.bucket])?;
        } else {
            tx.execute("UPDATE discord_voice_familiarity SET enabled=0,known=0,revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",
                params![k.persona,k.principal,k.bucket])?;
        }
        let marker=Self::read_familiarity(&tx,&k)?;
        tx.commit()?;Ok(marker)
    }
    fn read_familiarity(db:&Connection,k:&Key)->Result<Option<Familiarity>,MemoryError>{
        Ok(db.query_row("SELECT f.enabled,f.known,f.revision FROM discord_voice_familiarity f JOIN consent c
            ON f.persona=c.persona AND f.principal=c.principal AND f.bucket=c.bucket
            WHERE f.persona=?1 AND f.principal=?2 AND f.bucket=?3 AND c.enabled=1",
            params![k.persona,k.principal,k.bucket],|row|Ok(Familiarity{enabled:row.get(0)?,known:row.get(1)?,revision:row.get(2)?})).optional()?)
    }
    pub fn familiarity(&self,persona:&str,delivery:Delivery)->Result<Option<Familiarity>,MemoryError>{
        let k=access(persona,delivery,Scope::PortablePersonal)?;
        Self::read_familiarity(&self.db,&k)
    }
    /// Record only an actually addressed direct conversation after both
    /// authorizations, with the exact prior durable-consent revision.
    pub fn remember_contact(&mut self,persona:&str,delivery:Delivery,expected_revision:i64)->Result<bool,MemoryError>{
        let k=access(persona,delivery,Scope::PortablePersonal)?;
        if expected_revision<=0{return Ok(false);}
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed=tx.execute("UPDATE discord_voice_familiarity SET known=1
            WHERE persona=?1 AND principal=?2 AND bucket=?3 AND enabled=1 AND revision=?4 AND
              EXISTS(SELECT 1 FROM consent c WHERE c.persona=?1 AND c.principal=?2 AND c.bucket=?3 AND c.enabled=1)",
            params![k.persona,k.principal,k.bucket,expected_revision])?;
        tx.commit()?;Ok(changed==1)
    }

    /// Missing desktop preferences inherit the product default. Explicit
    /// revocations are rows too and must never be treated as missing.
    pub fn desktop_preference(&self, persona: &str) -> Result<Option<bool>, MemoryError> {
        let key = access(persona, Delivery::DesktopPrivate, Scope::DesktopOnly)?;
        Ok(self.db.query_row(
            "SELECT enabled FROM consent WHERE persona=?1 AND principal=?2 AND bucket=?3",
            params![key.persona,key.principal,key.bucket], |row| row.get(0),
        ).optional()?)
    }

    /// Initialize only the exact desktop-owner scope, and only if absent.
    /// This does not opt in Discord accounts or undo a persisted opt-out.
    pub fn default_desktop_on(&mut self, persona: &str) -> Result<(), MemoryError> {
        let key = access(persona, Delivery::DesktopPrivate, Scope::DesktopOnly)?;
        self.db.execute(
            "INSERT INTO consent(persona,principal,bucket,enabled,revision) VALUES(?1,?2,?3,1,1)
             ON CONFLICT(persona,principal,bucket) DO NOTHING",
            params![key.persona,key.principal,key.bucket],
        )?;
        Ok(())
    }

    /// Forget the current desktop owner's notes for one character without
    /// changing the setting. Bump the revision to fence all pending answers.
    pub fn clear_desktop(&mut self, persona: &str) -> Result<usize, MemoryError> {
        let key = access(persona, Delivery::DesktopPrivate, Scope::DesktopOnly)?;
        let tx = self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut count = tx.execute(
            "DELETE FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3",
            params![key.persona,key.principal,key.bucket],
        )?;
        count+=tx.execute("DELETE FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3",params![key.persona,key.principal,key.bucket])?;
        count+=hierarchy::clear_archive(&tx,&key)?;
        count+=unified::on_desktop_clear(&tx,&key)?;
        bump(&tx,&key)?;
        tx.commit()?;
        Ok(count)
    }

    /// A local Talk session may save only after the exact desktop-owner Memory
    /// consent revision has been captured. Session IDs are generated natively.
    pub fn conversation_ticket(&mut self,persona:&str,session:&str)->Result<Option<ConversationTicket>,MemoryError>{
        if !safe_id(session)||session.starts_with("archive-"){return Err(MemoryError::InvalidInput)}
        self.default_desktop_on(persona)?;
        let key=access(persona,Delivery::DesktopPrivate,Scope::DesktopOnly)?;
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ticket=if let Some(revision)=revision(&tx,&key)?{
            hierarchy::set_cursor(&tx,&key,session)?;
            Some(ConversationTicket{key,revision,session:session.into(),started_at:tx.query_row("SELECT unixepoch()",[],|r|r.get(0))?})
        }else{None};tx.commit()?;Ok(ticket)
    }
    pub fn conversation_authorized(&self,ticket:&ConversationTicket)->Result<bool,MemoryError>{
        Ok(revision(&self.db,&ticket.key)?==Some(ticket.revision))
    }
    /// Automatic call summaries have their own capacity and never overwrite
    /// user-edited notes. Reject stale, revoked, or out-of-order work atomically.
    pub fn save_conversation(&mut self,ticket:&ConversationTicket,covered:usize,summary:&str,semantic:bool)->Result<bool,MemoryError>{
        let summary=summary.trim();
        if covered==0||covered>i64::MAX as usize||summary.is_empty()||summary.len()>MAX_CONVERSATION_SUMMARY||summary.chars().any(|c|c.is_control()) {return Err(MemoryError::InvalidInput)}
        let k=&ticket.key; let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if revision(&tx,k)?!=Some(ticket.revision){return Ok(false)}
        if !hierarchy::can_write(&tx,k,&ticket.session)?{return Ok(false)}
        let changed=tx.execute("INSERT INTO local_conversation_summaries(persona,principal,bucket,session,summary,covered,semantic,updated_at,first_at) VALUES(?1,?2,?3,?4,?5,?6,?7,unixepoch(),?8)
            ON CONFLICT(persona,principal,bucket,session) DO UPDATE SET summary=excluded.summary,covered=excluded.covered,semantic=excluded.semantic,updated_at=excluded.updated_at
            WHERE excluded.covered>local_conversation_summaries.covered OR (excluded.covered=local_conversation_summaries.covered AND excluded.semantic>local_conversation_summaries.semantic)",params![k.persona,k.principal,k.bucket,ticket.session,summary,covered,semantic,ticket.started_at])?!=0;
        if changed {let now:i64=tx.query_row("SELECT unixepoch()",[],|r|r.get(0))?;hierarchy::compact(&tx,k,&ticket.session,now)?;}
        tx.commit()?;Ok(changed)
    }
    /// This read is only for local-owner review; portable/Discord memory never
    /// enumerates these summaries. Explicit capacity is visible, not eviction.
    pub fn conversations(&self,persona:&str)->Result<Vec<ConversationMemory>,MemoryError>{
        let k=access(persona,Delivery::DesktopPrivate,Scope::DesktopOnly)?;
        if revision(&self.db,&k)?.is_none(){return Ok(Vec::new())}
        hierarchy::all(&self.db,&k)
    }
    pub fn recall_conversations(&self,ticket:&ConversationTicket,request:&str)->Result<Vec<ConversationMemory>,MemoryError>{
        if !self.conversation_authorized(ticket)? {return Err(MemoryError::Unavailable)}
        Ok(hierarchy::recall(self.conversations(&ticket.key.persona)?,&ticket.session,request))
    }
    pub fn forget_conversation(&mut self,persona:&str,session:&str)->Result<bool,MemoryError>{
        if !safe_id(session){return Err(MemoryError::InvalidInput)}
        let k=access(persona,Delivery::DesktopPrivate,Scope::DesktopOnly)?;
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if revision(&tx,&k)?.is_none(){return Err(MemoryError::Unavailable)}
        let removed=hierarchy::forget(&tx,&k,session)?;
        if removed{bump(&tx,&k)?;}tx.commit()?;Ok(removed)
    }
    /// Explicit confirmed user write only. Never saves a raw input or audio by
    /// default. A short typed note does not confer any action permission.
    pub fn save(&mut self,persona:&str,delivery:Delivery,scope:Scope,approved:ApprovedSummary<'_>)->Result<(),MemoryError>{
        let key=access(persona,delivery,scope)?;
        let summary=approved.summary.trim();
        if !safe_id(approved.label) || summary.is_empty() || summary.len()>MAX_SUMMARY_BYTES
            || summary.chars().any(|character|character.is_control()){
            return Err(MemoryError::InvalidInput);
        }
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if revision(&tx,&key)?.is_none(){return Err(MemoryError::Unavailable);}
        let total:usize=tx.query_row("SELECT COUNT(*) FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3 AND label<>?4",
            params![key.persona,key.principal,key.bucket,approved.label],|row|row.get(0))?;
        if total>=MAX_NOTES{return Err(MemoryError::Capacity);}
        tx.execute(
            "INSERT INTO notes(persona,principal,bucket,label,summary,observed_at) VALUES(?1,?2,?3,?4,?5,unixepoch())
             ON CONFLICT(persona,principal,bucket,label) DO UPDATE SET summary=excluded.summary,observed_at=excluded.observed_at",
            params![key.persona,key.principal,key.bucket,approved.label,summary],
        )?;
        unified::origin(&tx,&key,delivery,approved.label)?;
        bump(&tx,&key)?;
        tx.commit()?;
        Ok(())
    }

    /// Import approved owner notes as a single transaction under a brand-new
    /// persona identity. Imported data never changes another persona or scope.
    pub fn import_desktop(&mut self,persona:&str,notes:&[ApprovedSummary<'_>])->Result<(),MemoryError>{
        let key=access(persona,Delivery::DesktopPrivate,Scope::DesktopOnly)?;
        let mut seen=std::collections::HashSet::new();
        if notes.len()>MAX_NOTES||notes.iter().any(|n|{
            let summary=n.summary.trim();
            !safe_id(n.label)||summary.is_empty()||summary.len()>MAX_SUMMARY_BYTES||
                n.summary.chars().any(char::is_control)||!seen.insert(n.label)
        }){return Err(MemoryError::InvalidInput)}
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("INSERT INTO consent(persona,principal,bucket,enabled,revision) VALUES(?1,?2,?3,1,1) ON CONFLICT DO NOTHING",
            params![key.persona,key.principal,key.bucket])?!=1{return Err(MemoryError::InvalidInput)}
        for note in notes {
            tx.execute("INSERT INTO notes(persona,principal,bucket,label,summary,observed_at) VALUES(?1,?2,?3,?4,?5,unixepoch())",
                params![key.persona,key.principal,key.bucket,note.label,note.summary.trim()])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn forget(&mut self,persona:&str,delivery:Delivery,scope:Scope,label:&str)->Result<bool,MemoryError>{
        let key=access(persona,delivery,scope)?;
        if !safe_id(label){return Err(MemoryError::InvalidInput);}
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if revision(&tx,&key)?.is_none(){return Err(MemoryError::Unavailable);}
        let removed=tx.execute("DELETE FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3 AND label=?4",
            params![key.persona,key.principal,key.bucket,label])?!=0;
        if removed {bump(&tx,&key)?;}
        tx.commit()?;
        Ok(removed)
    }

    /// Explicit review/export; unavailable for shared voice and public text.
    pub fn review(&mut self, persona:&str,delivery:Delivery,scope:Scope)->Result<Recall,MemoryError>{
        self.read(persona,delivery,scope,MAX_NOTES)
    }

    /// Only call for a deliberate private Memory-enabled request to Soulbot.
    /// This is not a permission grant for public Discord answers.
    pub fn recall(&mut self,persona:&str,delivery:Delivery,scope:Scope,explicit_request:bool)->Result<Recall,MemoryError>{
        if !explicit_request {return Err(MemoryError::Unavailable);}
        self.read(persona,delivery,scope,MAX_PROMPT_NOTES)
    }

    fn read(&mut self,persona:&str,delivery:Delivery,scope:Scope,limit:usize)->Result<Recall,MemoryError>{
        let key=access(persona,delivery,scope)?;
        let tx=self.db.transaction()?;
        let revision=revision(&tx,&key)?.ok_or(MemoryError::Unavailable)?;
        let notes={
            let mut query=tx.prepare(
                "SELECT label,summary,observed_at FROM notes WHERE persona=?1 AND principal=?2 AND bucket=?3 ORDER BY label LIMIT ?4"
            )?;
            let rows=query.query_map(params![key.persona,key.principal,key.bucket,limit],|row|
                Ok(MemoryNote{label:row.get(0)?,summary:row.get(1)?,observed_at:row.get(2)?}))?;
            rows.collect::<Result<Vec<_>,_>>()?
        };
        tx.commit()?;
        Ok(Recall{key,revision,notes})
    }

    pub fn still_authorized(&self,recall:&Recall,persona:&str,delivery:Delivery,scope:Scope)->Result<bool,MemoryError>{
        let key=access(persona,delivery,scope)?;
        if key!=recall.key{return Ok(false);}
        Ok(revision(&self.db,&key)?==Some(recall.revision))
    }
}
fn revision(db:&Connection,key:&Key)->Result<Option<i64>,MemoryError>{
    Ok(db.query_row("SELECT revision FROM consent WHERE persona=?1 AND principal=?2 AND bucket=?3 AND enabled=1",
        params![key.persona,key.principal,key.bucket],|row|row.get(0)).optional()?)
}
fn bump(db:&Connection,key:&Key)->Result<(),MemoryError>{
    db.execute("UPDATE consent SET revision=revision+1 WHERE persona=?1 AND principal=?2 AND bucket=?3",
        params![key.persona,key.principal,key.bucket])?;
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    fn db()->CharacterMemory{CharacterMemory::initialize(Connection::open_in_memory().unwrap()).unwrap()}
    fn private(account:u64,guild:u64,channel:u64)->Delivery{Delivery::DiscordEphemeral{account,guild,channel}}
    fn note(text:&str)->ApprovedSummary<'_>{ApprovedSummary{label:"style",summary:text}}

    #[test]
    fn combined_discord_consent_and_clear_are_person_scoped(){
        let mut store=db();
        let a=private(10,1,2);let away=private(10,3,4);let other=private(11,1,2);
        let scope=Scope::PortablePersonal;let room=Scope::ExactDiscordLocation;
        for (person,name) in [(a,"Alice"),(other,"Bob")]{
            store.set_discord_conversation_consent("souly",person,true,Some(name)).unwrap();
            store.save("souly",person,scope,note(name)).unwrap();
            assert!(store.familiarity("souly",person).unwrap().unwrap().enabled);
        }
        store.set_consent("souly",away,room,true).unwrap();
        store.save("souly",away,room,note("Legacy room")).unwrap();
        let prior=store.recall("souly",a,scope,true).unwrap();
        store.set_discord_conversation_consent("souly",a,false,None).unwrap();
        assert!(!store.still_authorized(&prior,"souly",a,scope).unwrap());
        assert!(store.discord_names("souly",a,scope,None).unwrap().is_none());
        assert!(!store.recall("souly",other,scope,true).unwrap().notes().is_empty());
        store.set_discord_conversation_consent("souly",a,true,Some("Alice")).unwrap();
        assert!(!store.recall("souly",a,scope,true).unwrap().notes().is_empty());
        store.clear_discord_account_memory("souly",a).unwrap();
        assert!(store.recall("souly",a,scope,true).unwrap().notes().is_empty());
        assert!(store.recall("souly",away,room,true).unwrap().notes().is_empty());
        assert!(store.discord_names("souly",a,scope,None).unwrap().unwrap().names().is_empty());
        assert!(!store.recall("souly",other,scope,true).unwrap().notes().is_empty());
        assert_eq!(store.discord_names("souly",other,scope,None).unwrap().unwrap().names()[0].value,"Bob");
    }

    #[test]
    fn discord_observed_aliases_require_explicit_private_scope_and_purge_on_revocation(){
        let mut store=db();let a=private(10,1,2);let same_account=private(10,3,4);let other=private(11,1,2);let scope=Scope::PortablePersonal;
        assert!(store.set_discord_names("souly",a,scope,true,Some("First")).is_err());
        for account in [a,other]{store.set_consent("souly",account,scope,true).unwrap();}
        assert!(store.discord_names("souly",a,scope,Some("First")).unwrap().is_none());
        store.set_discord_names("souly",a,scope,true,Some("First")).unwrap();
        store.set_discord_names("souly",other,scope,true,Some("First")).unwrap();
        let previous=store.discord_names("souly",a,scope,None).unwrap().unwrap();
        assert_eq!(previous.names()[0].value,"First");
        assert!(store.discord_names_still_authorized(&previous,"souly",same_account,scope));
        assert!(!store.discord_names_still_authorized(&previous,"souly",other,scope));
        let next=store.discord_names("souly",same_account,scope,Some("Renamed")).unwrap().unwrap();
        assert_eq!(next.names().iter().map(|name|(name.value.as_str(),name.current)).collect::<Vec<_>>(),vec![("Renamed",true),("First",false)]);
        assert!(!store.discord_names_still_authorized(&previous,"souly",a,scope));
        assert_eq!(store.discord_names("souly",other,scope,None).unwrap().unwrap().names().len(),1);
        assert!(store.discord_names("souly",Delivery::DiscordShared,scope,None).is_err());
        assert!(store.discord_names("souly",Delivery::DesktopPrivate,Scope::DesktopOnly,None).is_err());
        store.set_consent("souly",a,Scope::ExactDiscordLocation,true).unwrap();
        store.set_discord_names("souly",a,Scope::ExactDiscordLocation,true,Some("Room only")).unwrap();
        assert!(store.discord_names("souly",same_account,Scope::ExactDiscordLocation,None).unwrap().is_none());
        for name in ["A","B","C","D","E","F","G","H","I"]{store.discord_names("souly",a,scope,Some(name)).unwrap();}
        assert_eq!(store.discord_names("souly",a,scope,None).unwrap().unwrap().names().len(),8);
        store.set_discord_names("souly",a,scope,false,None).unwrap();assert!(store.discord_names("souly",a,scope,Some("Should not save")).unwrap().is_none());
        assert!(store.discord_names("souly",a,Scope::ExactDiscordLocation,None).unwrap().is_some());
        store.set_discord_names("souly",a,scope,true,None).unwrap();assert!(store.discord_names("souly",a,scope,None).unwrap().unwrap().names().is_empty());
        store.discord_names("souly",a,scope,Some("Again")).unwrap();store.set_consent("souly",a,scope,false).unwrap();store.set_consent("souly",a,scope,true).unwrap();assert!(store.discord_names("souly",a,scope,None).unwrap().is_none());
    }

    #[test]fn adaptive_hierarchy_compacts_same_day_and_preserves_every_call_count(){
        let mut store=db();let local=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        store.default_desktop_on("mario").unwrap();store.save("mario",local,scope,note("Keep manual note")).unwrap();
        let mut first=None;
        for i in 0..400 {
            let t=store.conversation_ticket("mario",&format!("call-{i:04}")).unwrap().unwrap();
            if i==0{first=Some(t.clone());}
            assert!(store.save_conversation(&t,2,&format!("Starforge project topic {i}. {}","Useful synthetic context ".repeat(50)),false).unwrap());
        }
        let rows=store.conversations("mario").unwrap();let primary=rows.iter().filter(|r|r.archive_level==0).collect::<Vec<_>>();let archived=rows.iter().filter(|r|r.archive_level>0).collect::<Vec<_>>();
        assert!(primary.len()<=hierarchy::PRIMARY_ROWS&&primary.len()>=12);
        assert!(primary.iter().map(|r|r.summary.len()).sum::<usize>()<=hierarchy::PRIMARY_BYTES);
        assert!(archived.len()<=hierarchy::ARCHIVE_ROWS&&archived.iter().map(|r|r.summary.len()).sum::<usize>()<=hierarchy::ARCHIVE_BYTES);
        assert!(archived.iter().any(|r|r.archive_level>1));
        assert_eq!(rows.iter().map(|r|r.sessions).sum::<usize>(),400);assert_eq!(rows.iter().map(|r|r.covered).sum::<usize>(),800);
        assert!(primary.iter().any(|r|r.session=="call-0399"));assert!(archived.iter().all(|r|r.first_at<=r.last_at&&!r.semantic));
        assert_eq!(store.review("mario",local,scope).unwrap().notes()[0].summary,"Keep manual note");
        assert!(!store.save_conversation(&first.unwrap(),3,"Late semantic result must not resurrect old primary",true).unwrap());
        let next=store.conversation_ticket("mario","call-next").unwrap().unwrap();
        assert!(store.recall_conversations(&next,"How are you today?").unwrap().iter().all(|r|r.archive_level==0));
        assert!(store.recall_conversations(&next,"Remind me about Starforge").unwrap().iter().any(|r|r.archive_level>0));
        assert!(store.recall_conversations(&next,"Ricordami cosa avevo detto").unwrap().iter().any(|r|r.archive_level>0));
        let archive=archived[0].session.clone();assert!(store.forget_conversation("mario",&archive).unwrap());
        assert!(!store.conversations("mario").unwrap().iter().any(|r|r.session==archive));
        assert!(store.conversations("rosa").unwrap().is_empty());
        store.set_consent("mario",local,scope,false).unwrap();assert!(store.conversations("mario").unwrap().is_empty());
        assert!(!store.save_conversation(&next,2,"Revoked",false).unwrap());
    }
    #[test]fn byte_pressure_compacts_before_primary_count_limit(){
        let mut store=db();let summary="x".repeat(1799);
        for i in 0..40 {let t=store.conversation_ticket("mario",&format!("large-{i:02}")).unwrap().unwrap();store.save_conversation(&t,1,&summary,false).unwrap();}
        let rows=store.conversations("mario").unwrap();assert_eq!(rows.iter().map(|r|r.sessions).sum::<usize>(),40);
        assert!(rows.iter().any(|r|r.archive_level>0));assert!(rows.iter().filter(|r|r.archive_level==0).map(|r|r.summary.len()).sum::<usize>()<=hierarchy::PRIMARY_BYTES);
    }
    #[test]fn age_promotes_older_groups_without_rigid_calendar_boundaries(){
        let mut store=db();let local=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        for i in 0..100 {let t=store.conversation_ticket("mario",&format!("aged-{i:03}")).unwrap().unwrap();store.save_conversation(&t,1,"Synthetic aged memory",false).unwrap();}
        store.db.execute("UPDATE local_conversation_summaries SET updated_at=unixepoch()-86400*40",[]).unwrap();
        store.db.execute("UPDATE local_conversation_archive SET first_at=unixepoch()-86400*90,last_at=unixepoch()-86400*80",[]).unwrap();
        let t=store.conversation_ticket("mario","latest").unwrap().unwrap();store.save_conversation(&t,1,"Newest session",false).unwrap();
        let rows=store.conversations("mario").unwrap();assert_eq!(rows.iter().map(|r|r.sessions).sum::<usize>(),101);
        assert!(rows.iter().any(|r|r.archive_level>=2));assert!(rows.iter().any(|r|r.session=="latest"&&r.archive_level==0));
        store.clear_desktop("mario").unwrap();assert!(store.conversations("mario").unwrap().is_empty());
        assert!(store.review("mario",local,scope).unwrap().notes().is_empty());
        assert!(!store.save_conversation(&t,2,"Stale after clear",true).unwrap());
    }
    #[test]fn failed_compaction_rolls_back_without_evicting_originals(){
        let mut store=db();for i in 0..hierarchy::PRIMARY_ROWS{
            let t=store.conversation_ticket("mario",&format!("fixture-{i}")).unwrap().unwrap();store.save_conversation(&t,1,"short synthetic memory",false).unwrap();
        }
        let before=store.conversations("mario").unwrap();assert_eq!(before.len(),hierarchy::PRIMARY_ROWS);
        store.db.execute_batch("CREATE TRIGGER reject_archive BEFORE INSERT ON local_conversation_archive BEGIN SELECT RAISE(ABORT,'synthetic failure'); END;").unwrap();
        let t=store.conversation_ticket("mario","new-call").unwrap().unwrap();assert!(store.save_conversation(&t,1,"Should fail without deletion",false).is_err());
        assert_eq!(store.conversations("mario").unwrap(),before);
        store.db.execute_batch("DROP TRIGGER reject_archive;").unwrap();assert!(store.save_conversation(&t,1,"Now safe",false).unwrap());
        assert_eq!(store.conversations("mario").unwrap().iter().map(|r|r.sessions).sum::<usize>(),hierarchy::PRIMARY_ROWS+1);
    }
    #[test]fn conversation_summary_is_separate_revision_fenced_and_monotonic(){
        let mut store=db();let local=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        let t=store.conversation_ticket("mario","call-1").unwrap().unwrap();
        assert!(store.save_conversation(&t,2,"First summary",false).unwrap());
        assert!(store.save_conversation(&t,3,"Later summary",false).unwrap());
        assert!(!store.save_conversation(&t,2,"Stale",true).unwrap());
        assert!(store.save_conversation(&t,3,"Semantic summary",true).unwrap());
        assert!(!store.save_conversation(&t,3,"Fallback",false).unwrap());
        assert_eq!(store.conversations("mario").unwrap()[0].summary,"Semantic summary");
        assert!(store.review("mario",local,scope).unwrap().notes().is_empty());
        assert!(store.conversations("other").unwrap().is_empty());
        assert!(store.recall_conversations(&t,"summary").unwrap().is_empty());
        let t2=store.conversation_ticket("mario","call-2").unwrap().unwrap();
        assert_eq!(store.recall_conversations(&t2,"semantic").unwrap()[0].session,"call-1");
        assert!(store.forget_conversation("mario","call-1").unwrap());
        assert!(!store.save_conversation(&t,4,"Should not resurrect",true).unwrap());
        assert!(!store.save_conversation(&t2,2,"Stale after forget",false).unwrap());
        let t3=store.conversation_ticket("mario","call-3").unwrap().unwrap();
        store.save_conversation(&t3,1,"Current",false).unwrap();store.clear_desktop("mario").unwrap();
        assert!(store.conversations("mario").unwrap().is_empty());assert!(!store.save_conversation(&t3,2,"Stale after clear",true).unwrap());
        store.set_consent("mario",local,scope,false).unwrap();assert!(store.conversation_ticket("mario","call-4").unwrap().is_none());
    }
    #[test] fn default_local_memory_does_not_override_explicit_disabling_or_discord() {
        let mut store=db();
        let private=private(1,10,20);
        assert!(store.desktop_preference("mario").unwrap().is_none());
        store.default_desktop_on("mario").unwrap();
        assert_eq!(store.desktop_preference("mario").unwrap(),Some(true));
        assert!(store.review("mario",private,Scope::PortablePersonal).is_err());
        store.set_consent("mario",Delivery::DesktopPrivate,Scope::DesktopOnly,false).unwrap();
        store.default_desktop_on("mario").unwrap();
        assert_eq!(store.desktop_preference("mario").unwrap(),Some(false));
        assert!(store.save("mario",Delivery::DesktopPrivate,Scope::DesktopOnly,note("not saved")).is_err());
    }

    #[test] fn imported_owner_memory_is_transactional_and_never_replaces_an_existing_character() {
        let mut store=db();
        let local=Delivery::DesktopPrivate;
        let scope=Scope::DesktopOnly;
        let discord=private(4,8,15);
        store.default_desktop_on("original").unwrap();
        store.save("original",local,scope,note("original memory")).unwrap();
        let good=ApprovedSummary{label:"language",summary:"Italian"};
        let repeated=ApprovedSummary{label:"language",summary:"Duplicate"};
        assert!(store.import_desktop("new",&[good,repeated]).is_err());
        assert!(store.desktop_preference("new").unwrap().is_none());
        assert!(store.import_desktop("original",&[note("overwrite")]).is_err());
        store.import_desktop("new",&[ApprovedSummary{label:"language",summary:"Italian"}]).unwrap();
        assert_eq!(store.review("original",local,scope).unwrap().notes()[0].summary,"original memory");
        assert_eq!(store.review("new",local,scope).unwrap().notes()[0].summary,"Italian");
        assert!(store.review("new",discord,Scope::PortablePersonal).is_err());
    }

    #[test] fn clearing_local_memory_preserves_other_scopes_and_fences_old_result() {
        let mut store=db();
        let desktop=Delivery::DesktopPrivate;
        let discord=private(4,8,15);
        for id in ["mario","rosa"] {
            store.default_desktop_on(id).unwrap();
            store.save(id,desktop,Scope::DesktopOnly,note(id)).unwrap();
        }
        store.set_consent("mario",discord,Scope::PortablePersonal,true).unwrap();
        store.save("mario",discord,Scope::PortablePersonal,note("remote")).unwrap();
        let old=store.recall("mario",desktop,Scope::DesktopOnly,true).unwrap();
        assert_eq!(store.clear_desktop("mario").unwrap(),1);
        assert_eq!(store.desktop_preference("mario").unwrap(),Some(true));
        assert!(store.review("mario",desktop,Scope::DesktopOnly).unwrap().notes().is_empty());
        assert!(!store.still_authorized(&old,"mario",desktop,Scope::DesktopOnly).unwrap());
        assert_eq!(store.review("rosa",desktop,Scope::DesktopOnly).unwrap().notes()[0].summary,"rosa");
        assert_eq!(store.review("mario",discord,Scope::PortablePersonal).unwrap().notes()[0].summary,"remote");
    }

    #[test] fn portable_facts_follow_only_the_same_persona_and_authenticated_account(){
        let mut store=db();let a=private(1,10,20);let b=private(1,11,21);
        let scope=Scope::PortablePersonal;
        assert!(matches!(store.save("mario",a,scope,note("Prefer brief answers.")),Err(MemoryError::Unavailable)));
        store.set_consent("mario",a,scope,true).unwrap();
        store.save("mario",a,scope,note("Prefer brief answers.")).unwrap();
        let data=store.recall("mario",b,scope,true).unwrap();
        assert_eq!(data.notes()[0].summary,"Prefer brief answers.");
        assert!(store.still_authorized(&data,"mario",b,scope).unwrap());
        for (persona,delivery) in [("rosa",b),("mario",private(2,11,21)),("mario",Delivery::DiscordShared),("mario",Delivery::DesktopPrivate)] {
            assert!(matches!(store.recall(persona,delivery,scope,true),Err(MemoryError::Unavailable)));
        }
        assert!(matches!(store.recall("mario",b,scope,false),Err(MemoryError::Unavailable)));
    }

    #[test] fn exact_location_never_follows_the_account_elsewhere(){
        let mut store=db();let a=private(1,10,20);let scope=Scope::ExactDiscordLocation;
        store.set_consent("mario",a,scope,true).unwrap();
        store.save("mario",a,scope,note("A private project.")).unwrap();
        for other in [private(1,10,21),private(1,11,20),private(2,10,20)]{
            store.set_consent("mario",other,scope,true).unwrap();
            assert!(store.review("mario",other,scope).unwrap().notes().is_empty());
        }
        store.set_consent("mario",a,Scope::PortablePersonal,true).unwrap();
        assert!(store.recall("mario",a,Scope::PortablePersonal,true).unwrap().notes().is_empty());
        let reply=store.recall("mario",a,scope,true).unwrap();
        assert!(!store.still_authorized(&reply,"mario",private(1,10,21),scope).unwrap());
    }

    #[test] fn edits_deletion_and_revocation_invalidate_stale_private_output(){
        let mut store=db();let a=private(1,10,20);let scope=Scope::PortablePersonal;
        store.set_consent("mario",a,scope,true).unwrap();
        store.save("mario",a,scope,note("Short replies.")).unwrap();
        let previous=store.recall("mario",a,scope,true).unwrap();
        store.save("mario",a,scope,note("Detailed answers.")).unwrap();
        assert!(!store.still_authorized(&previous,"mario",a,scope).unwrap());
        let changed=store.recall("mario",a,scope,true).unwrap();
        assert!(store.forget("mario",a,scope,"style").unwrap());
        assert!(!store.still_authorized(&changed,"mario",a,scope).unwrap());
        store.set_consent("mario",a,scope,false).unwrap();
        store.set_consent("mario",a,scope,true).unwrap();
        let after=store.recall("mario",a,scope,true).unwrap();
        assert!(after.notes().is_empty());
        assert!(!store.still_authorized(&changed,"mario",a,scope).unwrap());
    }

    #[test] fn desktop_identity_and_shared_outputs_fail_closed(){
        let mut store=db();let desktop=Delivery::DesktopPrivate;
        assert!(matches!(store.set_consent("mario",Delivery::DiscordShared,Scope::PortablePersonal,true),Err(MemoryError::Unavailable)));
        store.set_consent("mario",desktop,Scope::DesktopOnly,true).unwrap();
        store.save("mario",desktop,Scope::DesktopOnly,note("Prefer Italian.")).unwrap();
        assert!(matches!(store.review("mario",private(1,10,20),Scope::DesktopOnly),Err(MemoryError::Unavailable)));
        assert!(matches!(store.save("mario",desktop,Scope::DesktopOnly,note("A\nraw\ntranscript")),Err(MemoryError::InvalidInput)));
    }
    #[test]
    fn familiarity_is_separate_durable_account_consent_and_revocation_fences(){
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path=std::env::temp_dir().join(format!("soulbot-contact-{}-{now}.sqlite3",std::process::id()));
        let home=Delivery::DiscordEphemeral{account:42,guild:1,channel:2};
        let away=Delivery::DiscordEphemeral{account:42,guild:3,channel:4};
        let other=Delivery::DiscordEphemeral{account:43,guild:3,channel:4};
        let rev;
        {
            let mut db=CharacterMemory::open(&path).unwrap();
            assert!(db.set_familiarity("souly",home,true).is_err());
            db.set_consent("souly",home,Scope::PortablePersonal,true).unwrap();
            assert!(db.familiarity("souly",home).unwrap().is_none());
            rev=db.set_familiarity("souly",home,true).unwrap().unwrap().revision;
            assert!(!db.familiarity("souly",home).unwrap().unwrap().known);
            assert!(db.remember_contact("souly",home,rev).unwrap());
            assert!(!db.remember_contact("souly",other,rev).unwrap());
            assert!(db.familiarity("souly",Delivery::DesktopPrivate).is_err());
        }
        {
            let mut db=CharacterMemory::open(&path).unwrap();
            assert!(db.familiarity("souly",away).unwrap().unwrap().known);
            assert!(db.familiarity("other-character",away).unwrap().is_none());
            assert!(db.familiarity("souly",other).unwrap().is_none());
            db.set_consent("souly",away,Scope::PortablePersonal,false).unwrap();
            assert!(db.familiarity("souly",home).unwrap().is_none());
            assert!(!db.remember_contact("souly",home,rev).unwrap());
            db.set_consent("souly",home,Scope::PortablePersonal,true).unwrap();
            assert!(!db.familiarity("souly",away).unwrap().unwrap().enabled);
            let fresh=db.set_familiarity("souly",away,true).unwrap().unwrap();
            assert!(!fresh.known);assert_ne!(fresh.revision,rev);
            assert!(!db.remember_contact("souly",home,rev).unwrap());
            db.set_familiarity("souly",away,false).unwrap();
            assert!(!db.remember_contact("souly",home,fresh.revision).unwrap());
        }
        std::fs::remove_file(path).unwrap();
    }
}
