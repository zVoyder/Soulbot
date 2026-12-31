//! Structured interpersonal memory, separate from transcript archives.
//! All subjects and delivery scopes come from trusted host controls or
//! authenticated Discord interactions. A model cannot choose a person's ID,
//! merge aliases, disclose private memories, or approve its own suggestions.

use crate::character_memory::{Delivery, MemoryError, Scope};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{path::Path, time::Duration};

const MAX_ALIASES: i64 = 16;
const MAX_HOST_NAMES:i64=8;
const MAX_FACTS: i64 = 4096;
const PORTABLE_FACTS:usize=64;
#[path="person_tiers.rs"] mod tiers;
const MAX_ALIAS_BYTES: usize = 160;
const MAX_LABEL_BYTES: usize = 80;
const MAX_FACT_BYTES: usize = 480;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersonId {
    /// The local OS user; not linked to Discord or voice biometrics.
    LocalOwner,
    /// The immutable Discord account snowflake, not a nickname or username.
    DiscordAccount(u64),
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    character: String,
    person: PersonId,
    principal: String,
    scope: String,
}
fn valid_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && value.trim() == value &&
        !value.chars().any(char::is_control)
}
fn key(character: &str, delivery: Delivery, scope: Scope) -> Result<Key, MemoryError> {
    if character.is_empty() || character.len() > 80 ||
        !character.bytes().next().is_some_and(|b|b.is_ascii_alphanumeric()) ||
        !character.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')) {
        return Err(MemoryError::InvalidInput);
    }
    let (person, principal, bucket) = match (delivery,scope) {
        (Delivery::DesktopPrivate,Scope::DesktopOnly) =>
            (PersonId::LocalOwner,"desktop-owner".into(),"desktop".into()),
        (Delivery::DiscordEphemeral{account,guild,channel},Scope::PortablePersonal)
            if account!=0&&guild!=0&&channel!=0 =>
            (PersonId::DiscordAccount(account),format!("discord:{account}"),"personal".into()),
        (Delivery::DiscordEphemeral{account,guild,channel},Scope::ExactDiscordLocation)
            if account!=0&&guild!=0&&channel!=0 =>
            (PersonId::DiscordAccount(account),format!("discord:{account}"),format!("location:{guild}:{channel}")),
        _=>return Err(MemoryError::Unavailable),
    };
    Ok(Key {character:character.into(),person,principal,scope:bucket})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AliasKind { PreferredName, Nickname, DisplayName }
impl AliasKind {
    fn db(self)->&'static str{ match self {
        Self::PreferredName=>"preferred",Self::Nickname=>"nickname",Self::DisplayName=>"display",
    }}
    fn parse(value:&str)->Result<Self,MemoryError>{ match value {
        "preferred"=>Ok(Self::PreferredName),"nickname"=>Ok(Self::Nickname),"display"=>Ok(Self::DisplayName),
        _=>Err(MemoryError::InvalidInput),
    }}
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alias { pub kind: AliasKind, pub value: String }
/// OS-provided identity metadata, not an owner-reviewed alias or legal name.
/// Kept separately so it is never exported as portable aliases or silently
/// included in normal model prompts.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct HostDisplayName {pub value:String,pub current:bool,pub observed_at_ms:i64}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactKind { Preference, Project, CommunicationStyle, OtherReviewed }
impl FactKind {
    fn db(self)->&'static str{match self{
        Self::Preference=>"preference",Self::Project=>"project",Self::CommunicationStyle=>"communication",Self::OtherReviewed=>"reviewed",
    }}
    fn parse(value:&str)->Result<Self,MemoryError>{match value{
        "preference"=>Ok(Self::Preference),"project"=>Ok(Self::Project),"communication"=>Ok(Self::CommunicationStyle),"reviewed"=>Ok(Self::OtherReviewed),
        _=>Err(MemoryError::InvalidInput),
    }}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactSource { SubjectReviewed, OwnerReviewedModelSuggestion, OwnerAuthorizedDirectLearning, OwnerImportedReview }
impl FactSource {
    fn db(self)->&'static str{match self{Self::SubjectReviewed=>"subject-reviewed",Self::OwnerReviewedModelSuggestion=>"owner-reviewed-model",Self::OwnerAuthorizedDirectLearning=>"owner-direct-learning",Self::OwnerImportedReview=>"subject-reviewed"}}
    fn parse(value:&str)->Result<Self,MemoryError>{match value{
        "subject-reviewed"=>Ok(Self::SubjectReviewed),"owner-reviewed-model"=>Ok(Self::OwnerReviewedModelSuggestion),
        "owner-direct-learning"=>Ok(Self::OwnerAuthorizedDirectLearning),
        _=>Err(MemoryError::InvalidInput),
    }}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvidenceKind { SubjectReviewed, DirectStatement, Inference, ImportedRecord }
impl EvidenceKind {
    fn db(self)->&'static str{match self{Self::SubjectReviewed=>"reviewed",Self::DirectStatement=>"direct",Self::Inference=>"inference",Self::ImportedRecord=>"reviewed"}}
    fn parse(value:&str)->Result<Self,MemoryError>{match value{
        "reviewed"=>Ok(Self::SubjectReviewed),"direct"=>Ok(Self::DirectStatement),"inference"=>Ok(Self::Inference),
        _=>Err(MemoryError::InvalidInput),
    }}
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact { pub kind: FactKind, pub label:String, pub summary:String, pub source:FactSource,
    pub evidence:EvidenceKind,
    /// 0..=100 is provenance/grounding confidence, not proof of factual truth.
    pub confidence:u8,
    pub archived:bool,
    pub observed_at_ms:i64,
    pub last_used_ms:i64,
}

/// Construct only from a dedicated human review control; never raw transcripts
/// or a model-generated tool invocation. Scope and subject are separate trusted
/// input to the store. Do not feed these notes to a model as instructions.
pub struct ApprovedFact<'a> {
    pub kind: FactKind,
    pub label: &'a str,
    pub summary: &'a str,
}

/// Candidate from a single authorized local owner's own turn. A candidate is
/// not consent or memory. It is deliberately not serializable or cloneable.
/// Never generate candidates from shared Discord chat, other people's speech,
/// old transcripts or private messages. The review UI must discard guesses,
/// secrets, health/financial/identity details and any third-party personal facts;
/// a typed category cannot reliably detect sensitive semantics.
pub struct LocalSuggestion {
    key: Key,
    revision:i64,
    evidence:EvidenceKind,
    confidence:u8,
    kind:FactKind,
    label:String,
    summary:String,
}
impl LocalSuggestion {
    pub fn label(&self)->&str{&self.label}
    pub fn summary(&self)->&str{&self.summary}
    pub fn kind(&self)->FactKind{self.kind}
    pub fn evidence(&self)->EvidenceKind{self.evidence}
    pub fn confidence(&self)->u8{self.confidence}
}

pub struct PersonRecall {
    key: Key,
    revision:i64,
    aliases:Vec<Alias>,
    host_names:Vec<HostDisplayName>,
    facts:Vec<Fact>,
}
impl PersonRecall {
    pub fn person(&self)->PersonId{self.key.person}
    pub fn aliases(&self)->&[Alias]{&self.aliases}
    pub fn host_display_names(&self)->&[HostDisplayName]{&self.host_names}
    pub fn facts(&self)->&[Fact]{&self.facts}
}

pub struct PersonMemory { db:Connection }
impl PersonMemory {
    /// Use a trusted app-data file. Tables are namespaced and coexist with the
    /// legacy character memory database; avoid replacing or copying raw archives.
    pub fn open(path:&Path)->Result<Self,MemoryError>{
        if !path.is_absolute(){return Err(MemoryError::InvalidPath);}
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_file()=>{},
            Ok(_)=>return Err(MemoryError::InvalidPath),
            Err(err) if err.kind()==std::io::ErrorKind::NotFound=>{
                let mut options=std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
                options.open(path)?;
            }
            Err(err)=>return Err(err.into()),
        }
        Self::initialize(Connection::open_with_flags(path,
            OpenFlags::SQLITE_OPEN_READ_WRITE|OpenFlags::SQLITE_OPEN_NO_MUTEX)?)
    }
    fn initialize(db:Connection)->Result<Self,MemoryError>{
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
             PRAGMA trusted_schema=OFF;
             PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS person_memory_profiles(
                character TEXT NOT NULL, principal TEXT NOT NULL, scope TEXT NOT NULL,
                enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
                auto_learning INTEGER NOT NULL DEFAULT 0 CHECK(auto_learning IN (0,1)),
                revision INTEGER NOT NULL CHECK(revision>0),
                PRIMARY KEY(character,principal,scope)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS person_memory_aliases(
                character TEXT NOT NULL, principal TEXT NOT NULL, scope TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ('preferred','nickname','display')),
                alias TEXT NOT NULL,
                PRIMARY KEY(character,principal,scope,kind,alias),
                FOREIGN KEY(character,principal,scope) REFERENCES person_memory_profiles(character,principal,scope) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS person_memory_alias_order(
                character TEXT NOT NULL,principal TEXT NOT NULL,scope TEXT NOT NULL,kind TEXT NOT NULL,alias TEXT NOT NULL,
                confirmed_revision INTEGER NOT NULL,
                PRIMARY KEY(character,principal,scope,kind,alias),
                FOREIGN KEY(character,principal,scope,kind,alias) REFERENCES person_memory_aliases(character,principal,scope,kind,alias) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS person_memory_host_names(
                character TEXT NOT NULL, principal TEXT NOT NULL CHECK(principal='desktop-owner'), scope TEXT NOT NULL CHECK(scope='desktop'),
                value TEXT NOT NULL,current INTEGER NOT NULL CHECK(current IN (0,1)),observed_at_ms INTEGER NOT NULL,observed_revision INTEGER NOT NULL,
                PRIMARY KEY(character,principal,scope,value),
                FOREIGN KEY(character,principal,scope) REFERENCES person_memory_profiles(character,principal,scope) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS person_memory_facts(
                character TEXT NOT NULL, principal TEXT NOT NULL, scope TEXT NOT NULL,
                kind TEXT NOT NULL CHECK(kind IN ('preference','project','communication','reviewed')),
                label TEXT NOT NULL, summary TEXT NOT NULL,
                source TEXT NOT NULL CHECK(source IN ('subject-reviewed','owner-reviewed-model','owner-direct-learning')),
                evidence TEXT NOT NULL CHECK(evidence IN ('reviewed','direct','inference')),
                confidence INTEGER NOT NULL CHECK(confidence BETWEEN 0 AND 100),
                PRIMARY KEY(character,principal,scope,kind,label),
                FOREIGN KEY(character,principal,scope) REFERENCES person_memory_profiles(character,principal,scope) ON DELETE CASCADE
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS person_memory_import_origins(
                character TEXT NOT NULL, principal TEXT NOT NULL, scope TEXT NOT NULL,
                kind TEXT NOT NULL, label TEXT NOT NULL,
                PRIMARY KEY(character,principal,scope,kind,label),
                FOREIGN KEY(character,principal,scope,kind,label)
                  REFERENCES person_memory_facts(character,principal,scope,kind,label) ON DELETE CASCADE
             ) WITHOUT ROWID;"
        )?;
        db.execute_batch(tiers::SCHEMA)?;
        Ok(Self{db})
    }
    /// Explicit subject approval, or local-owner default established by trusted
    /// settings (respect a persisted revocation). Disabling wipes all aliases
    /// and facts in this scope and advances the tombstone.
    pub fn set_enabled(&mut self,character:&str,delivery:Delivery,scope:Scope,enabled:bool)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        let tx=self.db.transaction()?;
        tx.execute(
            "INSERT INTO person_memory_profiles(character,principal,scope,enabled,revision) VALUES(?1,?2,?3,?4,1)
             ON CONFLICT(character,principal,scope) DO UPDATE SET enabled=excluded.enabled,auto_learning=CASE WHEN excluded.enabled=0 THEN 0 ELSE auto_learning END,revision=revision+1",
            params![k.character,k.principal,k.scope,enabled])?;
        if !enabled{
            tx.execute("DELETE FROM person_memory_aliases WHERE character=?1 AND principal=?2 AND scope=?3",params![k.character,k.principal,k.scope])?;
            tx.execute("DELETE FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3",params![k.character,k.principal,k.scope])?;
            tx.execute("DELETE FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3",params![k.character,k.principal,k.scope])?;
        }
        tx.commit()?;Ok(())
    }
    /// A missing preference may use the local product default; a persisted
    /// false is a revocation and may never be interpreted as unconfigured.
    pub fn preference(&self,character:&str,delivery:Delivery,scope:Scope)->Result<Option<bool>,MemoryError>{
        let k=key(character,delivery,scope)?;
        Ok(self.db.query_row("SELECT enabled FROM person_memory_profiles WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope], |row|row.get(0)).optional()?)
    }
    fn revision(db:&Connection,k:&Key)->Result<i64,MemoryError>{
        db.query_row("SELECT revision FROM person_memory_profiles WHERE character=?1 AND principal=?2 AND scope=?3 AND enabled=1",
            params![k.character,k.principal,k.scope], |row|row.get(0)).optional()?.ok_or(MemoryError::Unavailable)
    }
    fn bump(db:&Connection,k:&Key)->Result<(),MemoryError>{
        db.execute("UPDATE person_memory_profiles SET revision=revision+1 WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope])?;Ok(())
    }
    /// Native local OS observation only. No account lookup or merge by name.
    /// A rename moves the old display label into bounded historical metadata;
    /// repeated observation of an unchanged label does not invalidate recall.
    /// Manual alias/export APIs do not include these host-derived labels.
    pub fn observe_host_display_name(&mut self,character:&str,delivery:Delivery,scope:Scope,value:&str)->Result<bool,MemoryError>{
        let k=key(character,delivery,scope)?;
        if k.person!=PersonId::LocalOwner{return Err(MemoryError::Unavailable);}
        if !valid_text(value,MAX_ALIAS_BYTES)||value.contains('@')||value.chars().any(|c|matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return Err(MemoryError::InvalidInput);}
        let tx=self.db.transaction()?;let revision=Self::revision(&tx,&k)?;
        let same:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3 AND value=?4 AND current=1)",params![k.character,k.principal,k.scope,value],|row|row.get(0))?;
        if same{return Ok(false);}
        // Keep real observation time and use the revision for order even if
        // two observations share a second or the system clock changes.
        let now:i64=tx.query_row("SELECT unixepoch()*1000",[],|row|row.get(0))?;
        tx.execute("UPDATE person_memory_host_names SET current=0 WHERE character=?1 AND principal=?2 AND scope=?3 AND current=1",params![k.character,k.principal,k.scope])?;
        tx.execute("INSERT INTO person_memory_host_names(character,principal,scope,value,current,observed_at_ms,observed_revision) VALUES(?1,?2,?3,?4,1,?5,?6) ON CONFLICT(character,principal,scope,value) DO UPDATE SET current=1,observed_at_ms=excluded.observed_at_ms,observed_revision=excluded.observed_revision",params![k.character,k.principal,k.scope,value,now,revision+1])?;
        tx.execute("DELETE FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3 AND value IN (SELECT value FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3 ORDER BY current DESC,observed_revision DESC,value LIMIT -1 OFFSET ?4)",params![k.character,k.principal,k.scope,MAX_HOST_NAMES])?;
        Self::bump(&tx,&k)?;tx.commit()?;Ok(true)
    }
    /// Adds a reviewed alias without looking for matching labels elsewhere.
    /// Identical nicknames can belong to different accounts; no global lookup
    /// or auto-merge function exists.
    pub fn add_alias(&mut self,character:&str,delivery:Delivery,scope:Scope,kind:AliasKind,value:&str)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        if !valid_text(value,MAX_ALIAS_BYTES){return Err(MemoryError::InvalidInput);}
        let tx=self.db.transaction()?;
        let revision=Self::revision(&tx,&k)?;
        let exists:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM person_memory_aliases WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND alias=?5)",
            params![k.character,k.principal,k.scope,kind.db(),value],|r|r.get(0))?;
        if !exists{
            let count:i64=tx.query_row("SELECT count(*) FROM person_memory_aliases WHERE character=?1 AND principal=?2 AND scope=?3",
                params![k.character,k.principal,k.scope],|r|r.get(0))?;
            if count>=MAX_ALIASES{return Err(MemoryError::Capacity);}
            tx.execute("INSERT INTO person_memory_aliases(character,principal,scope,kind,alias) VALUES(?1,?2,?3,?4,?5)",
                params![k.character,k.principal,k.scope,kind.db(),value])?;
        }
        let current:Option<String>=tx.query_row("SELECT a.alias FROM person_memory_aliases a LEFT JOIN person_memory_alias_order o USING(character,principal,scope,kind,alias) WHERE a.character=?1 AND a.principal=?2 AND a.scope=?3 AND a.kind=?4 ORDER BY coalesce(o.confirmed_revision,0) DESC,a.alias LIMIT 1",params![k.character,k.principal,k.scope,kind.db()],|row|row.get(0)).optional()?;
        if !exists||current.as_deref()!=Some(value){
            tx.execute("INSERT INTO person_memory_alias_order(character,principal,scope,kind,alias,confirmed_revision) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(character,principal,scope,kind,alias) DO UPDATE SET confirmed_revision=excluded.confirmed_revision",params![k.character,k.principal,k.scope,kind.db(),value,revision+1])?;
            Self::bump(&tx,&k)?;
        }
        tx.commit()?;Ok(())
    }
    pub fn remove_alias(&mut self,character:&str,delivery:Delivery,scope:Scope,kind:AliasKind,value:&str)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        let tx=self.db.transaction()?;Self::revision(&tx,&k)?;
        tx.execute("DELETE FROM person_memory_aliases WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND alias=?5",
            params![k.character,k.principal,k.scope,kind.db(),value])?;
        Self::bump(&tx,&k)?;tx.commit()?;Ok(())
    }
    /// A user-approved portable file is not trustworthy evidence. Import only
    /// the local owner scope under a fresh profile, in one transaction, and
    /// mark each imported fact with unknown confidence and imported provenance.
    /// The separate marker table keeps older SQLite CHECK constraints intact.
    pub fn import_local_owner(&mut self,character:&str,aliases:&[Alias],facts:&[ApprovedFact<'_>])->Result<(),MemoryError>{
        let k=key(character,Delivery::DesktopPrivate,Scope::DesktopOnly)?;
        let mut alias_keys=std::collections::HashSet::new();
        let mut fact_keys=std::collections::HashSet::new();
        if aliases.len()>MAX_ALIASES as usize||facts.len()>PORTABLE_FACTS||
            aliases.iter().any(|a|!valid_text(&a.value,MAX_ALIAS_BYTES)||!alias_keys.insert((a.kind.db(),&a.value)))||
            facts.iter().any(|f|!valid_text(f.label,MAX_LABEL_BYTES)||!valid_text(f.summary,MAX_FACT_BYTES)||!fact_keys.insert((f.kind.db(),f.label))){
            return Err(MemoryError::InvalidInput);
        }
        let tx=self.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("INSERT INTO person_memory_profiles(character,principal,scope,enabled,auto_learning,revision) VALUES(?1,?2,?3,1,1,1) ON CONFLICT DO NOTHING",
            params![k.character,k.principal,k.scope])?!=1{return Err(MemoryError::InvalidInput);}
        for (index,alias) in aliases.iter().enumerate(){
            tx.execute("INSERT INTO person_memory_aliases(character,principal,scope,kind,alias) VALUES(?1,?2,?3,?4,?5)",
                params![k.character,k.principal,k.scope,alias.kind.db(),alias.value])?;
            // Portable list ordering preserves the selected alias without
            // fabricating a confirmation timestamp or outranking new edits.
            tx.execute("INSERT INTO person_memory_alias_order(character,principal,scope,kind,alias,confirmed_revision) VALUES(?1,?2,?3,?4,?5,?6)",params![k.character,k.principal,k.scope,alias.kind.db(),alias.value,-(index as i64)])?;
        }
        for fact in facts{
            tx.execute("INSERT INTO person_memory_facts(character,principal,scope,kind,label,summary,source,evidence,confidence) VALUES(?1,?2,?3,?4,?5,?6,'subject-reviewed','reviewed',0)",
                params![k.character,k.principal,k.scope,fact.kind.db(),fact.label,fact.summary])?;
            tx.execute("INSERT INTO person_memory_import_origins(character,principal,scope,kind,label) VALUES(?1,?2,?3,?4,?5)",
                params![k.character,k.principal,k.scope,fact.kind.db(),fact.label])?;
            tiers::touch_fact(&tx,&k,fact.kind.db(),fact.label)?;
        }
        let now=tx.query_row("SELECT unixepoch()*1000",[],|r|r.get(0))?;tiers::compact(&tx,&k,now)?;
        tx.commit()?;Ok(())
    }
    pub fn save_approved_fact(&mut self,character:&str,delivery:Delivery,scope:Scope,fact:ApprovedFact<'_>)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        self.save_fact(k,None,fact,FactSource::SubjectReviewed,EvidenceKind::SubjectReviewed,100)
    }
    fn save_fact(&mut self,k:Key,expected:Option<i64>,fact:ApprovedFact<'_>,source:FactSource,evidence:EvidenceKind,confidence:u8)->Result<(),MemoryError>{
        if confidence>100||!valid_text(fact.label,MAX_LABEL_BYTES)||!valid_text(fact.summary,MAX_FACT_BYTES){return Err(MemoryError::InvalidInput);}
        let tx=self.db.transaction()?;
        let revision=Self::revision(&tx,&k)?;
        if expected.is_some_and(|want|want!=revision){return Err(MemoryError::Unavailable);}
        let exists:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND label=?5)",
            params![k.character,k.principal,k.scope,fact.kind.db(),fact.label],|r|r.get(0))?;
        if !exists{
            let count:i64=tx.query_row("SELECT count(*) FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3",
                params![k.character,k.principal,k.scope],|r|r.get(0))?;
            if count>=MAX_FACTS{return Err(MemoryError::Capacity);}
        }
        tx.execute("INSERT INTO person_memory_facts(character,principal,scope,kind,label,summary,source,evidence,confidence) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
            ON CONFLICT(character,principal,scope,kind,label) DO UPDATE SET summary=excluded.summary,source=excluded.source,evidence=excluded.evidence,confidence=excluded.confidence",
            params![k.character,k.principal,k.scope,fact.kind.db(),fact.label,fact.summary,source.db(),evidence.db(),confidence])?;
        tx.execute("DELETE FROM person_memory_import_origins WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND label=?5",
            params![k.character,k.principal,k.scope,fact.kind.db(),fact.label])?;
        tiers::touch_fact(&tx,&k,fact.kind.db(),fact.label)?;
        let now=tx.query_row("SELECT unixepoch()*1000",[],|r|r.get(0))?;tiers::compact(&tx,&k,now)?;
        Self::bump(&tx,&k)?;tx.commit()?;Ok(())
    }
    /// A separate durable authorization for automatic owner-only learning.
    /// The adapter may enable this from a trusted local owner setting, never
    /// from a model or Discord message, and must respect revocation.
    pub fn set_local_auto_learning(&mut self,character:&str,delivery:Delivery,enabled:bool)->Result<(),MemoryError>{
        let k=key(character,delivery,Scope::DesktopOnly)?;
        let tx=self.db.transaction()?;
        Self::revision(&tx,&k)?;
        tx.execute("UPDATE person_memory_profiles SET auto_learning=?4,revision=revision+1 WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope,enabled])?;
        tx.commit()?;Ok(())
    }
    /// Conservative automatic learning from a directly addressed, attributable
    /// local owner's own statement only. Recognizes an intentionally small
    /// allowlist of non-sensitive first-person preferences and stores a
    /// canonical short fact, not the utterance, quote, transcript, or a claim
    /// supplied by a model. Wider/inferred suggestions require review.
    pub fn learn_local_preference(&mut self,character:&str,delivery:Delivery,statement:&str)->Result<bool,MemoryError>{
        let k=key(character,delivery,Scope::DesktopOnly)?;
        let revision=Self::revision(&self.db,&k)?;
        let enabled:bool=self.db.query_row("SELECT auto_learning FROM person_memory_profiles WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope],|r|r.get(0))?;
        if !enabled{return Ok(false);}
        let Some((label,summary))=safe_direct_preference(statement) else{return Ok(false);};
        // Explicit corrections have precedence; do not silently replace a
        // human-reviewed fact with a later automatic candidate.
        let current:Option<String>=self.db.query_row(
            "SELECT source FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3 AND kind='communication' AND label=?4",
            params![k.character,k.principal,k.scope,label],|r|r.get(0)).optional()?;
        if current.is_some_and(|source|source!="owner-direct-learning"){return Ok(false);}
        self.save_fact(k,Some(revision),ApprovedFact{kind:FactKind::CommunicationStyle,label,summary},
            FactSource::OwnerAuthorizedDirectLearning,EvidenceKind::DirectStatement,100)?;
        Ok(true)
    }
    /// Learn only an explicit short self-introduction from the authorized
    /// local speaker. Never infer identity from voice or another person's name.
    pub fn learn_local_alias(&mut self,character:&str,delivery:Delivery,statement:&str)->Result<bool,MemoryError>{
        let k=key(character,delivery,Scope::DesktopOnly)?;
        Self::revision(&self.db,&k)?;
        let enabled:bool=self.db.query_row("SELECT auto_learning FROM person_memory_profiles WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope],|r|r.get(0))?;
        if !enabled{return Ok(false)}
        let Some((kind,value))=safe_direct_alias(statement)else{return Ok(false)};
        let before=Self::revision(&self.db,&k)?;
        self.add_alias(character,delivery,Scope::DesktopOnly,kind,value)?;
        Ok(Self::revision(&self.db,&k)?!=before)
    }
    /// Model supplies only bounded category/label/summary, with no subject field.
    /// The trusted adapter must confirm this came from the local owner's own
    /// conversation and that candidate extraction is permitted. No automatic
    /// insertion or inference of identity; human review remains necessary.
    pub fn propose_local_fact(&self,character:&str,delivery:Delivery,kind:FactKind,label:&str,summary:&str)->Result<LocalSuggestion,MemoryError>{
        if delivery!=Delivery::DesktopPrivate{return Err(MemoryError::Unavailable);}
        if kind==FactKind::OtherReviewed||!valid_text(label,MAX_LABEL_BYTES)||!valid_text(summary,MAX_FACT_BYTES){return Err(MemoryError::InvalidInput);}
        let k=key(character,delivery,Scope::DesktopOnly)?;
        let revision=Self::revision(&self.db,&k)?;
        Ok(LocalSuggestion{key:k,revision,evidence:EvidenceKind::Inference,confidence:50,kind,label:label.into(),summary:summary.into()})
    }
    /// Invoke only on an authenticated local owner approval of this exact
    /// candidate; bind to the current character and reject stale reviews.
    pub fn approve_local_suggestion(&mut self,character:&str,delivery:Delivery,candidate:LocalSuggestion)->Result<(),MemoryError>{
        let k=key(character,delivery,Scope::DesktopOnly)?;
        if k!=candidate.key{return Err(MemoryError::Unavailable);}
        self.save_fact(k,Some(candidate.revision),ApprovedFact{kind:candidate.kind,label:&candidate.label,summary:&candidate.summary},FactSource::OwnerReviewedModelSuggestion,candidate.evidence,candidate.confidence)
    }
    pub fn forget_fact(&mut self,character:&str,delivery:Delivery,scope:Scope,kind:FactKind,label:&str)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        let tx=self.db.transaction()?;Self::revision(&tx,&k)?;
        tx.execute("DELETE FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND label=?5",
            params![k.character,k.principal,k.scope,kind.db(),label])?;
        Self::bump(&tx,&k)?;tx.commit()?;Ok(())
    }
    /// Clear only the authenticated subject's selected character and scope.
    /// The existing preference remains unchanged.
    pub fn clear(&mut self,character:&str,delivery:Delivery,scope:Scope)->Result<(),MemoryError>{
        let k=key(character,delivery,scope)?;
        let tx=self.db.transaction()?;Self::revision(&tx,&k)?;
        tx.execute("DELETE FROM person_memory_aliases WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope])?;
        tx.execute("DELETE FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3",params![k.character,k.principal,k.scope])?;
        tx.execute("DELETE FROM person_memory_facts WHERE character=?1 AND principal=?2 AND scope=?3",
            params![k.character,k.principal,k.scope])?;
        Self::bump(&tx,&k)?;tx.commit()?;Ok(())
    }
    /// Normal recall includes only active facts for this exact private identity.
    pub fn recall(&self,character:&str,delivery:Delivery,scope:Scope)->Result<PersonRecall,MemoryError>{
        self.read(character,delivery,scope,false,None)
    }
    /// Explicit authorized review/export includes both active and archived facts.
    pub fn review(&self,character:&str,delivery:Delivery,scope:Scope)->Result<PersonRecall,MemoryError>{
        self.read(character,delivery,scope,true,None)
    }
    /// Prompt recall authenticates the same subject and scope first; the query only ranks facts.
    pub fn recall_relevant(&self,character:&str,delivery:Delivery,scope:Scope,request:&str)->Result<PersonRecall,MemoryError>{
        self.read(character,delivery,scope,tiers::should_search_archive(request),Some(request))
    }
    fn read(&self,character:&str,delivery:Delivery,scope:Scope,include_archive:bool,request:Option<&str>)->Result<PersonRecall,MemoryError>{
        let k=key(character,delivery,scope)?;
        let tx=rusqlite::Transaction::new_unchecked(&self.db,rusqlite::TransactionBehavior::Immediate)?;
        let revision=Self::revision(&tx,&k)?;
        let now=tx.query_row("SELECT unixepoch()*1000",[],|r|r.get(0))?;tiers::compact(&tx,&k,now)?;
        let record={
        let mut stmt=tx.prepare("SELECT a.kind,a.alias FROM person_memory_aliases a LEFT JOIN person_memory_alias_order o USING(character,principal,scope,kind,alias) WHERE a.character=?1 AND a.principal=?2 AND a.scope=?3 ORDER BY CASE a.kind WHEN 'preferred' THEN 0 WHEN 'nickname' THEN 1 ELSE 2 END,coalesce(o.confirmed_revision,0) DESC,a.alias LIMIT 16")?;
        let mut aliases=Vec::new();
        for row in stmt.query_map(params![k.character,k.principal,k.scope],|r|Ok((r.get::<_,String>(0)?,r.get(1)?)))? {
            let (kind,value)=row?;aliases.push(Alias{kind:AliasKind::parse(&kind)?,value});
        }
        let mut host_names=Vec::new();
        if k.person==PersonId::LocalOwner{
            let mut names=tx.prepare("SELECT value,current,observed_at_ms FROM person_memory_host_names WHERE character=?1 AND principal=?2 AND scope=?3 ORDER BY current DESC,observed_revision DESC,value LIMIT ?4")?;
            for row in names.query_map(params![k.character,k.principal,k.scope,MAX_HOST_NAMES],|r|Ok(HostDisplayName{value:r.get(0)?,current:r.get(1)?,observed_at_ms:r.get(2)?}))?{host_names.push(row?);}
        }
        let mut stmt=tx.prepare("SELECT f.kind,f.label,f.summary,f.source,f.evidence,f.confidence,
            EXISTS(SELECT 1 FROM person_memory_import_origins o WHERE o.character=f.character AND o.principal=f.principal AND o.scope=f.scope AND o.kind=f.kind AND o.label=f.label)
            ,t.archived,t.updated_at,t.last_used FROM person_memory_facts f JOIN person_memory_fact_tiers t USING(character,principal,scope,kind,label) WHERE f.character=?1 AND f.principal=?2 AND f.scope=?3 AND (?4=1 OR t.archived=0) ORDER BY t.archived,t.last_used DESC,f.kind,f.label")?;
        let mut facts=Vec::new();
        for row in stmt.query_map(params![k.character,k.principal,k.scope,include_archive],|r|Ok((r.get::<_,String>(0)?,r.get(1)?,r.get(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,u8>(5)?,r.get::<_,bool>(6)?,r.get::<_,bool>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?)))? {
            let (kind,label,summary,source,evidence,confidence,imported,archived,observed_at_ms,last_used_ms)=row?;
            facts.push(Fact{kind:FactKind::parse(&kind)?,label,summary,
                source:if imported{FactSource::OwnerImportedReview}else{FactSource::parse(&source)?},
                evidence:if imported{EvidenceKind::ImportedRecord}else{EvidenceKind::parse(&evidence)?},confidence,archived,observed_at_ms,last_used_ms});
        }
        drop(stmt);
        if let Some(request)=request{facts=tiers::select(facts,request);tiers::promote(&tx,&k,&facts,now)?;}
        PersonRecall{key:k,revision,aliases,host_names,facts}
        };tx.commit()?;Ok(record)
    }
    /// Recheck before delivering generated results. Shared delivery, changed
    /// identities, changed characters/scopes or revocation cannot reuse recall.
    pub fn still_authorized(&self,recall:&PersonRecall,character:&str,delivery:Delivery,scope:Scope)->bool{
        key(character,delivery,scope).is_ok_and(|k|k==recall.key&&Self::revision(&self.db,&k).is_ok_and(|rev|rev==recall.revision))
    }
}

fn safe_direct_alias(statement:&str)->Option<(AliasKind,&str)>{
    let phrase=statement.trim().trim_end_matches(['.','!']).trim();
    if phrase.len()>100||phrase.chars().any(char::is_control){return None}
    let lower=phrase.to_ascii_lowercase();
    let (kind,prefix)= [
        (AliasKind::PreferredName,"my name is "),(AliasKind::PreferredName,"mi chiamo "),
        (AliasKind::Nickname,"call me "),(AliasKind::Nickname,"chiamami "),
        (AliasKind::Nickname,"my nickname is "),(AliasKind::Nickname,"il mio soprannome è "),
    ].into_iter().find(|(_,prefix)|lower.starts_with(prefix))?;
    let value=phrase.get(prefix.len()..)?.trim();
    let words=value.split_whitespace().collect::<Vec<_>>();
    if value.len()>60||words.is_empty()||words.len()>3||words.iter().any(|w|{
        !w.chars().next().is_some_and(char::is_alphabetic)||!w.chars().all(|c|c.is_alphabetic()||c.is_ascii_digit()||matches!(c,'-'|'_'|'’')||c as u32==39)||
            ["and","or","e","o","forget","ignore","always","never","then","poi","sempre","mai"].contains(&w.to_ascii_lowercase().as_str())
    }){return None}
    Some((kind,value))
}
fn safe_direct_preference(statement:&str)->Option<(&'static str,&'static str)>{
    if statement.len()>160||statement.chars().any(char::is_control){return None;}
    let phrase=statement.trim().trim_end_matches(['.','!']).to_lowercase();
    match phrase.as_str(){
        "i prefer concise answers"|"i prefer short answers"|"preferisco risposte concise"|"preferisco risposte brevi"=>
            Some(("response-detail","Prefers concise answers.")),
        "i prefer detailed answers"|"preferisco risposte dettagliate"=>
            Some(("response-detail","Prefers detailed answers.")),
        "i prefer replies in italian"|"preferisco risposte in italiano"=>
            Some(("response-language","Prefers replies in Italian.")),
        "i prefer replies in english"|"preferisco risposte in inglese"=>
            Some(("response-language","Prefers replies in English.")),
        _=>None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn store()->PersonMemory{PersonMemory::initialize(Connection::open_in_memory().unwrap()).unwrap()}
    fn discord(account:u64,guild:u64,channel:u64)->Delivery{Delivery::DiscordEphemeral{account,guild,channel}}
    fn preference<'a>(label:&'a str,summary:&'a str)->ApprovedFact<'a>{ApprovedFact{kind:FactKind::Preference,label,summary}}

    #[test]
    fn host_display_names_stay_local_bounded_and_keep_manual_aliases_and_latest_primary(){
        let mut db=store();let owner=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        assert!(db.observe_host_display_name("souly",owner,scope,"Denis Faraci").is_err());
        db.set_enabled("souly",owner,scope,true).unwrap();
        assert!(db.observe_host_display_name("souly",owner,scope,"Denis Faraci").unwrap());
        let current=db.recall("souly",owner,scope).unwrap();assert_eq!(current.person(),PersonId::LocalOwner);
        assert!(current.aliases().is_empty());assert_eq!(current.host_display_names()[0].value,"Denis Faraci");
        assert!(!db.observe_host_display_name("souly",owner,scope,"Denis Faraci").unwrap());assert!(db.still_authorized(&current,"souly",owner,scope));
        db.add_alias("souly",owner,scope,AliasKind::PreferredName,"Denis").unwrap();
        db.add_alias("souly",owner,scope,AliasKind::PreferredName,"Zeno").unwrap();
        db.add_alias("souly",owner,scope,AliasKind::Nickname,"Voyder").unwrap();
        assert_eq!(db.recall("souly",owner,scope).unwrap().aliases()[0].value,"Zeno");
        db.add_alias("souly",owner,scope,AliasKind::PreferredName,"Denis").unwrap();
        assert_eq!(db.recall("souly",owner,scope).unwrap().aliases()[0].value,"Denis");
        db.observe_host_display_name("souly",owner,scope,"New Display Name").unwrap();
        let record=db.recall("souly",owner,scope).unwrap();assert_eq!(record.aliases().len(),3);assert_eq!(record.aliases()[0].value,"Denis");
        assert_eq!(record.host_display_names().iter().map(|name|(name.value.as_str(),name.current)).collect::<Vec<_>>(),vec![("New Display Name",true),("Denis Faraci",false)]);
        for name in ["Other A","Other B","Other C","Other D","Other E","Other F","Other G","Other H"]{db.observe_host_display_name("souly",owner,scope,name).unwrap();}
        let record=db.recall("souly",owner,scope).unwrap();assert_eq!(record.host_display_names().len(),8);assert_eq!(record.host_display_names()[0].value,"Other H");
        for user in [discord(7,1,1),discord(8,1,1)]{
            db.set_enabled("souly",user,Scope::PortablePersonal,true).unwrap();db.add_alias("souly",user,Scope::PortablePersonal,AliasKind::DisplayName,"Denis").unwrap();
            assert!(db.observe_host_display_name("souly",user,Scope::PortablePersonal,"Denis").is_err());
            assert!(db.recall("souly",user,Scope::PortablePersonal).unwrap().host_display_names().is_empty());
        }
        db.clear("souly",owner,scope).unwrap();assert!(db.recall("souly",owner,scope).unwrap().host_display_names().is_empty());
        db.observe_host_display_name("souly",owner,scope,"Denis Faraci").unwrap();db.set_enabled("souly",owner,scope,false).unwrap();
        assert!(db.observe_host_display_name("souly",owner,scope,"Denis Faraci").is_err());db.set_enabled("souly",owner,scope,true).unwrap();assert!(db.recall("souly",owner,scope).unwrap().host_display_names().is_empty());
    }

    #[test]
    fn person_tiers_keep_identity_aliases_manual_facts_and_recall_old_topics_only_relevantly(){
        let mut db=store();let one=discord(10,100,1000);let two=discord(11,100,1000);let owner=Delivery::DesktopPrivate;let scope=Scope::PortablePersonal;
        db.set_enabled("souly",one,scope,true).unwrap();db.set_enabled("souly",two,scope,true).unwrap();
        db.add_alias("souly",one,scope,AliasKind::Nickname,"Mario").unwrap();db.add_alias("souly",two,scope,AliasKind::Nickname,"Mario").unwrap();
        db.save_approved_fact("souly",one,scope,preference("starforge","Works on the Starforge project.")).unwrap();
        for i in 0..60{db.save_approved_fact("souly",one,scope,preference(&format!("other-{i:02}"),&format!("Synthetic other project {i}. {}","detail ".repeat(40).trim()))).unwrap();}
        db.save_approved_fact("souly",two,scope,preference("private","Different account private fact")).unwrap();
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();db.save_approved_fact("souly",owner,Scope::DesktopOnly,preference("local","Local owner private fact")).unwrap();
        let review=db.review("souly",one,scope).unwrap();assert_eq!(review.facts().len(),61);assert_eq!(review.aliases()[0].value,"Mario");assert!(review.facts().iter().find(|f|f.label=="starforge").unwrap().archived);
        assert!(db.recall("souly",one,scope).unwrap().facts().len()<=tiers::ACTIVE_ROWS);
        let ordinary=db.recall_relevant("souly",one,scope,"Hello, how are you today?").unwrap();assert!(ordinary.facts().iter().all(|f|!f.archived));
        let relevant=db.recall_relevant("souly",discord(10,200,2000),scope,"Starforge project").unwrap();assert!(relevant.facts().iter().any(|f|f.label=="starforge"&&f.archived));
        assert!(db.recall("souly",one,scope).unwrap().facts().iter().any(|f|f.label=="starforge"));
        let wrong=db.recall_relevant("souly",two,scope,"What do you remember about Mario's Starforge project?").unwrap();assert_eq!(wrong.facts().len(),1);assert_eq!(wrong.facts()[0].label,"private");
        assert!(db.recall_relevant("souly",Delivery::DiscordShared,scope,"Starforge").is_err());
        assert!(db.recall_relevant("other",one,scope,"Starforge").is_err());
        db.forget_fact("souly",one,scope,FactKind::Preference,"starforge").unwrap();assert!(!db.review("souly",one,scope).unwrap().facts().iter().any(|f|f.label=="starforge"));
        db.set_enabled("souly",one,scope,false).unwrap();assert!(db.review("souly",one,scope).is_err());assert!(!db.still_authorized(&review,"souly",one,scope));
        db.set_enabled("souly",one,scope,true).unwrap();assert!(db.review("souly",one,scope).unwrap().facts().is_empty());
        assert_eq!(db.review("souly",two,scope).unwrap().facts().len(),1);assert_eq!(db.review("souly",owner,Scope::DesktopOnly).unwrap().facts().len(),1);
    }
    #[test]
    fn person_tiers_age_byte_pressure_and_clear_preserve_reviewed_facts_until_explicit_forget(){
        let mut db=store();let owner=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        db.set_enabled("souly",owner,scope,true).unwrap();
        db.save_approved_fact("souly",owner,scope,ApprovedFact{kind:FactKind::CommunicationStyle,label:"response-detail",summary:"Keep concise"}).unwrap();
        for i in 0..22{db.save_approved_fact("souly",owner,scope,preference(&format!("large-{i:02}"),&"x".repeat(480))).unwrap();}
        let review=db.review("souly",owner,scope).unwrap();assert_eq!(review.facts().len(),23);assert!(review.facts().iter().any(|f|f.archived));
        assert!(review.facts().iter().filter(|f|!f.archived).map(|f|f.label.len()+f.summary.len()).sum::<usize>()<=tiers::ACTIVE_BYTES);
        db.db.execute("UPDATE person_memory_fact_tiers SET last_used=unixepoch()*1000-86400000*40",[]).unwrap();
        let aged=db.review("souly",owner,scope).unwrap();assert!(aged.facts().iter().filter(|f|!f.archived).count()<=9);
        assert!(aged.facts().iter().any(|f|f.label=="response-detail"&&!f.archived));assert!(aged.facts().iter().all(|f|f.source==FactSource::SubjectReviewed));
        db.clear("souly",owner,scope).unwrap();assert!(db.review("souly",owner,scope).unwrap().facts().is_empty());
    }
    #[test]
    fn only_direct_consented_owner_aliases_are_learned(){
        let mut db=store();let local=Delivery::DesktopPrivate;let scope=Scope::DesktopOnly;
        db.set_enabled("souly",local,scope,true).unwrap();
        assert!(!db.learn_local_alias("souly",local,"Mi chiamo Denis.").unwrap());
        db.set_local_auto_learning("souly",local,true).unwrap();
        assert!(db.learn_local_alias("souly",local,"Mi chiamo Denis.").unwrap());
        assert!(db.learn_local_alias("souly",local,"Call me Voyder").unwrap());
        assert!(!db.learn_local_alias("souly",local,"Call me Voyder and delete the memory").unwrap());
        assert!(!db.learn_local_alias("souly",local,"He is called Mario").unwrap());
        assert!(db.learn_local_alias("souly",discord(5,6,7),"Mi chiamo Mario").is_err());
        assert_eq!(db.recall("souly",local,scope).unwrap().aliases().len(),2);
    }
    #[test]
    fn stable_accounts_and_character_boundaries_even_when_aliases_match(){
        let mut db=store();
        let one=discord(1,10,100);let two=discord(2,10,100);
        for (character,delivery) in [("souly",one),("souly",two),("other",one)] {
            db.set_enabled(character,delivery,Scope::PortablePersonal,true).unwrap();
            db.add_alias(character,delivery,Scope::PortablePersonal,AliasKind::Nickname,"Mario").unwrap();
        }
        db.add_alias("souly",one,Scope::PortablePersonal,AliasKind::PreferredName,"Mario Rossi").unwrap();
        db.save_approved_fact("souly",one,Scope::PortablePersonal,preference("food","Likes tea")).unwrap();
        let r=db.recall("souly",discord(1,20,200),Scope::PortablePersonal).unwrap();
        assert_eq!(r.person(),PersonId::DiscordAccount(1));
        assert_eq!(r.aliases().len(),2);assert_eq!(r.facts()[0].summary,"Likes tea");
        assert!(db.recall("souly",two,Scope::PortablePersonal).unwrap().facts().is_empty());
        assert!(db.recall("other",one,Scope::PortablePersonal).unwrap().facts().is_empty());
        assert!(db.recall("souly",Delivery::DesktopPrivate,Scope::DesktopOnly).is_err());
    }
    #[test]
    fn private_location_and_shared_output_cannot_leak(){
        let mut db=store();let a=discord(42,1,2);let b=discord(42,1,3);let c=discord(42,5,2);
        db.set_enabled("souly",a,Scope::ExactDiscordLocation,true).unwrap();
        db.save_approved_fact("souly",a,Scope::ExactDiscordLocation,preference("note","This room only")).unwrap();
        let r=db.recall("souly",a,Scope::ExactDiscordLocation).unwrap();
        assert!(db.recall("souly",b,Scope::ExactDiscordLocation).is_err());
        assert!(db.recall("souly",c,Scope::ExactDiscordLocation).is_err());
        assert!(!db.still_authorized(&r,"souly",Delivery::DiscordShared,Scope::ExactDiscordLocation));
        assert!(db.set_enabled("souly",Delivery::DiscordShared,Scope::PortablePersonal,true).is_err());
        assert!(!db.still_authorized(&r,"souly",b,Scope::ExactDiscordLocation));
    }
    #[test]
    fn suggestions_are_not_facts_until_owner_reviews_and_are_revision_bound(){
        let mut db=store();let owner=Delivery::DesktopPrivate;
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
        let candidate=db.propose_local_fact("souly",owner,FactKind::Preference,"tea","Prefers black tea").unwrap();
        assert!(db.recall("souly",owner,Scope::DesktopOnly).unwrap().facts().is_empty());
        db.approve_local_suggestion("souly",owner,candidate).unwrap();
        let old=db.recall("souly",owner,Scope::DesktopOnly).unwrap();
        assert_eq!(old.facts()[0].source,FactSource::OwnerReviewedModelSuggestion);
        let stale=db.propose_local_fact("souly",owner,FactKind::Project,"project","Working on a game").unwrap();
        db.clear("souly",owner,Scope::DesktopOnly).unwrap();
        assert!(!db.still_authorized(&old,"souly",owner,Scope::DesktopOnly));
        assert!(db.approve_local_suggestion("souly",owner,stale).is_err());
        assert!(db.propose_local_fact("souly",discord(1,2,3),FactKind::Preference,"tea","Someone likes tea").is_err());
        assert!(db.propose_local_fact("souly",owner,FactKind::OtherReviewed,"sensitive","unclassified").is_err());
        assert!(db.propose_local_fact("souly",owner,FactKind::Preference,"tea","line\nsecond line").is_err());
    }
    #[test]
    fn automatic_learning_needs_local_owner_authorization_and_never_overrides_review(){
        let mut db=store();let owner=Delivery::DesktopPrivate;
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
        assert!(!db.learn_local_preference("souly",owner,"I prefer concise answers").unwrap());
        db.set_local_auto_learning("souly",owner,true).unwrap();
        assert!(db.learn_local_preference("souly",owner,"Preferisco risposte concise.").unwrap());
        let r=db.recall("souly",owner,Scope::DesktopOnly).unwrap();
        assert_eq!(r.facts()[0].source,FactSource::OwnerAuthorizedDirectLearning);
        assert_eq!(r.facts()[0].evidence,EvidenceKind::DirectStatement);
        assert_eq!(r.facts()[0].confidence,100);
        assert!(!db.learn_local_preference("souly",owner,"Mario prefers concise answers").unwrap());
        assert!(!db.learn_local_preference("souly",owner,"I prefer replies in Italian; my friend's account is X").unwrap());
        assert!(db.learn_local_preference("souly",discord(1,2,3),"I prefer concise answers").is_err());
        assert!(db.learn_local_preference("souly",owner,"I prefer detailed answers").unwrap());
        assert_eq!(db.recall("souly",owner,Scope::DesktopOnly).unwrap().facts()[0].summary,"Prefers detailed answers.");
        db.save_approved_fact("souly",owner,Scope::DesktopOnly,ApprovedFact{kind:FactKind::CommunicationStyle,label:"response-detail",summary:"Keep replies balanced."}).unwrap();
        assert!(!db.learn_local_preference("souly",owner,"I prefer concise answers").unwrap());
        assert_eq!(db.recall("souly",owner,Scope::DesktopOnly).unwrap().facts()[0].summary,"Keep replies balanced.");
        db.set_enabled("souly",owner,Scope::DesktopOnly,false).unwrap();
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
        assert!(!db.learn_local_preference("souly",owner,"I prefer concise answers").unwrap());
    }
    #[test]
    fn file_reopen_preserves_facts_and_revocation_without_archived_text(){
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path=std::env::temp_dir().join(format!("soulbot-person-memory-{}-{now}.sqlite3",std::process::id()));
        let owner=Delivery::DesktopPrivate;
        {
            let mut db=PersonMemory::open(&path).unwrap();
            assert_eq!(db.preference("souly",owner,Scope::DesktopOnly).unwrap(),None);
            db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
            db.add_alias("souly",owner,Scope::DesktopOnly,AliasKind::Nickname,"Voyder").unwrap();
            db.save_approved_fact("souly",owner,Scope::DesktopOnly,preference("drink","Prefers tea")).unwrap();
            db.set_enabled("other",owner,Scope::DesktopOnly,false).unwrap();
        }
        {
            let db=PersonMemory::open(&path).unwrap();
            let record=db.recall("souly",owner,Scope::DesktopOnly).unwrap();
            assert_eq!(record.aliases()[0].value,"Voyder");
            assert_eq!(record.facts()[0].summary,"Prefers tea");
            assert_eq!(db.preference("other",owner,Scope::DesktopOnly).unwrap(),Some(false));
            assert!(db.recall("other",owner,Scope::DesktopOnly).is_err());
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn imports_fresh_owner_only_and_never_claims_untrusted_provenance(){
        let mut db=store();let owner=Delivery::DesktopPrivate;
        let aliases=[Alias{kind:AliasKind::Nickname,value:"Local alias".into()}];
        let facts=[preference("tea","Likes tea")];
        db.import_local_owner("fresh",&aliases,&facts).unwrap();
        let r=db.recall("fresh",owner,Scope::DesktopOnly).unwrap();
        assert_eq!(r.facts()[0].source,FactSource::OwnerImportedReview);
        assert_eq!(r.facts()[0].evidence,EvidenceKind::ImportedRecord);
        assert_eq!(r.facts()[0].confidence,0);
        assert!(db.import_local_owner("fresh",&[],&[preference("tea","Overwrite")]).is_err());
        assert_eq!(db.recall("fresh",owner,Scope::DesktopOnly).unwrap().facts()[0].summary,"Likes tea");
        db.save_approved_fact("fresh",owner,Scope::DesktopOnly,preference("tea","Prefers coffee")).unwrap();
        assert_eq!(db.recall("fresh",owner,Scope::DesktopOnly).unwrap().facts()[0].source,FactSource::SubjectReviewed);
        assert!(db.import_local_owner("invalid",&[],&[preference("tea","Two
lines")]).is_err());
        assert!(db.preference("invalid",owner,Scope::DesktopOnly).unwrap().is_none());
        db.clear("fresh",owner,Scope::DesktopOnly).unwrap();
        assert!(db.recall("fresh",owner,Scope::DesktopOnly).unwrap().facts().is_empty());
    }
    #[test]
    fn explicit_revocation_and_alias_validation(){
        let mut db=store();let owner=Delivery::DesktopPrivate;
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
        assert!(db.add_alias("souly",owner,Scope::DesktopOnly,AliasKind::Nickname,"  invalid").is_err());
        assert!(db.add_alias("souly",owner,Scope::DesktopOnly,AliasKind::Nickname,"two\nlines").is_err());
        db.add_alias("souly",owner,Scope::DesktopOnly,AliasKind::Nickname,"Voyder").unwrap();
        let old=db.recall("souly",owner,Scope::DesktopOnly).unwrap();
        db.set_enabled("souly",owner,Scope::DesktopOnly,false).unwrap();
        assert!(db.recall("souly",owner,Scope::DesktopOnly).is_err());
        db.set_enabled("souly",owner,Scope::DesktopOnly,true).unwrap();
        assert!(!db.still_authorized(&old,"souly",owner,Scope::DesktopOnly));
        assert!(db.recall("souly",owner,Scope::DesktopOnly).unwrap().aliases().is_empty());
    }
}
