//! Lossless semantic fact-tier indexing. Facts, aliases, provenance, reviewed
//! corrections and identity keys stay intact; only their active/secondary flag
//! changes. No other person's facts enter a recall candidate set.
use super::{Connection,Fact,Key,MemoryError,params};
use std::collections::BTreeSet;
pub(super) const ACTIVE_ROWS:usize=24;
pub(super) const ACTIVE_BYTES:usize=10*1024;
const KEEP_RECENT:usize=8;
const AGE_MILLIS:i64=30*24*3600*1000;
pub(super) const SCHEMA:&str="
 CREATE TABLE IF NOT EXISTS person_memory_fact_tiers(
  character TEXT NOT NULL,principal TEXT NOT NULL,scope TEXT NOT NULL,kind TEXT NOT NULL,label TEXT NOT NULL,
  archived INTEGER NOT NULL CHECK(archived IN(0,1)),updated_at INTEGER NOT NULL,last_used INTEGER NOT NULL,
  PRIMARY KEY(character,principal,scope,kind,label),
  FOREIGN KEY(character,principal,scope,kind,label) REFERENCES person_memory_facts(character,principal,scope,kind,label) ON DELETE CASCADE
 ) WITHOUT ROWID;
 INSERT OR IGNORE INTO person_memory_fact_tiers(character,principal,scope,kind,label,archived,updated_at,last_used)
  SELECT character,principal,scope,kind,label,0,unixepoch()*1000,unixepoch()*1000 FROM person_memory_facts;";

fn clock(db:&Connection,k:&Key,now:i64)->Result<i64,MemoryError>{
    Ok(db.query_row("SELECT MAX(?4,COALESCE(MAX(last_used),0)+1) FROM person_memory_fact_tiers WHERE character=?1 AND principal=?2 AND scope=?3",params![k.character,k.principal,k.scope,now],|r|r.get(0))?)
}
pub(super) fn touch_fact(db:&Connection,k:&Key,kind:&str,label:&str)->Result<(),MemoryError>{
    let now=db.query_row("SELECT unixepoch()*1000",[],|r|r.get(0))?;let stamp=clock(db,k,now)?;
    db.execute("INSERT INTO person_memory_fact_tiers(character,principal,scope,kind,label,archived,updated_at,last_used)
      VALUES(?1,?2,?3,?4,?5,0,?6,?6)
      ON CONFLICT(character,principal,scope,kind,label) DO UPDATE SET archived=0,updated_at=excluded.updated_at,last_used=excluded.last_used",
        params![k.character,k.principal,k.scope,kind,label,stamp])?;Ok(())
}
#[derive(Debug)]struct Candidate{kind:String,label:String,bytes:usize,last_used:i64,pinned:bool,reviewed:bool}
fn active(db:&Connection,k:&Key)->Result<Vec<Candidate>,MemoryError>{
    let mut q=db.prepare("SELECT f.kind,f.label,length(CAST(f.label AS BLOB))+length(CAST(f.summary AS BLOB)),t.last_used,f.source
        FROM person_memory_facts f JOIN person_memory_fact_tiers t USING(character,principal,scope,kind,label)
        WHERE f.character=?1 AND f.principal=?2 AND f.scope=?3 AND t.archived=0 ORDER BY t.last_used DESC,t.updated_at DESC,f.kind,f.label")?;
    let rows=q.query_map(params![k.character,k.principal,k.scope],|r|{
        let kind:String=r.get(0)?;let label:String=r.get(1)?;let source:String=r.get(4)?;
        let pinned=kind=="communication"&&matches!(label.as_str(),"response-language"|"response-detail");
        Ok(Candidate{kind,label,bytes:r.get(2)?,last_used:r.get(3)?,pinned,reviewed:source!="owner-direct-learning"})
    })?;Ok(rows.collect::<Result<Vec<_>,_>>()?)
}
/// Aged, low-relevance records move to secondary without rewriting their text.
/// Pressure is checked on bytes and count, even if all facts were learned today.
pub(super) fn compact(db:&Connection,k:&Key,now:i64)->Result<(),MemoryError>{
    let mut rows=active(db,k)?;
    // Keep eight recently used facts and the two stable conversation settings, if present.
    let protected=rows.iter().take(KEEP_RECENT).map(|r|(r.kind.clone(),r.label.clone())).collect::<BTreeSet<_>>();
    let mut bytes=rows.iter().map(|r|r.bytes).sum::<usize>();let mut count=rows.len();
    rows.sort_by_key(|r|(r.pinned,r.reviewed,r.last_used));
    for r in rows{
        if r.pinned||protected.contains(&(r.kind.clone(),r.label.clone())){continue;}
        let pressure=count>ACTIVE_ROWS||bytes>ACTIVE_BYTES;
        let aged=now.saturating_sub(r.last_used)>=AGE_MILLIS;
        if !pressure&&!aged{continue;}
        db.execute("UPDATE person_memory_fact_tiers SET archived=1 WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND label=?5",
            params![k.character,k.principal,k.scope,r.kind,r.label])?;
        count=count.saturating_sub(1);bytes=bytes.saturating_sub(r.bytes);
    }
    if count>ACTIVE_ROWS||bytes>ACTIVE_BYTES{return Err(MemoryError::Capacity)}
    Ok(())
}
fn terms(s:&str)->BTreeSet<String>{
    const COMMON:&[&str]=&["about","what","which","when","where","that","this","with","have","from","tell","could","would","should","your","please","remember","recall","memory","conversation","thing","things","something","anything","everything","information","details","different","program","project","progetto","probably","actually","discussed","parlato","parlare","ricordi","ricorda","ricordami","memoria","conversazione","quello","questa","questo","quale","quali","cosa","come","dove","quando","anche","ancora","prima","dopo","della","delle","degli","dello","dalle","dalla","sono","siamo","stato","stata","fatto","fare","avere","potresti","sulla","sulle","sullo","sugli","perché","perche","molto","tutto","tutti","loro","nostro","vostro","dettagli","informazioni","qualcosa","qualsiasi","programma","differente","semplicemente","├╝ber","diese","haben","erinnerst","gespr├ñch","avec","dans","quoi","quelle","vous","nous","souvenir","sobre","cuando","donde","cual","recuerdas","conversaci├│n"];
    s.split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>=4).map(str::to_lowercase).filter(|w|!COMMON.contains(&w.as_str())).take(128).collect()
}
fn explicit_recall(s:&str)->bool{
    let lower=s.to_lowercase();["remember","recall","what do you know about me","previously","ricord","cosa sai di me","avevo detto","erinner","souviens","recuerd"].iter().any(|needle|lower.contains(needle))
}
/// Bounded retrieval for the same authenticated person. Secondary records can
/// only be returned on explicit recall or genuinely overlapping topics. No
/// alias lookup or name-based key switching occurs here.
pub(super) fn should_search_archive(request:&str)->bool{explicit_recall(request)||!terms(request).is_empty()}
pub(super) fn select(mut facts:Vec<Fact>,request:&str)->Vec<Fact>{
    let query=terms(request);let explicit=explicit_recall(request);let mut primary=Vec::new();let mut secondary=Vec::new();
    for f in facts.drain(..){
        let members=terms(&format!("{} {}",f.label,f.summary));let mut overlap=query.intersection(&members);let score=overlap.clone().count();let distinct=overlap.any(|w|w.chars().count()>=7);
        let priority=f.kind.db()=="communication"&&matches!(f.label.as_str(),"response-language"|"response-detail");
        if f.archived {if explicit||score>=2||distinct{secondary.push((priority,score,f));}}
        else{primary.push((priority,score,f));}
    }
    let rank=|a:&(bool,usize,Fact)|(std::cmp::Reverse(a.0),std::cmp::Reverse(a.1));
    primary.sort_by_key(rank);secondary.sort_by_key(rank);
    let secondary=secondary.into_iter().take(2).map(|(_,_,f)|f).collect::<Vec<_>>();
    let mut result=primary.into_iter().take(6-secondary.len()).map(|(_,_,f)|f).collect::<Vec<_>>();result.extend(secondary);result
}
pub(super) fn promote(db:&Connection,k:&Key,facts:&[Fact],now:i64)->Result<(),MemoryError>{
    let stamp=clock(db,k,now)?;
    for f in facts{
        // Do not change provenance or fact revision: only usage metadata.
        db.execute("UPDATE person_memory_fact_tiers SET archived=0,last_used=?6 WHERE character=?1 AND principal=?2 AND scope=?3 AND kind=?4 AND label=?5",
            params![k.character,k.principal,k.scope,f.kind.db(),f.label,stamp])?;
    }
    compact(db,k,now)
}