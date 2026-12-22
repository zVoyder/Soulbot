//! Adaptive owner-local summary tiers. Every compaction is part of the same
//! SQLite transaction as the triggering write: no source row is removed unless
//! its bounded replacement is inserted first. Manual facts/notes are untouched.
use super::{Connection,ConversationMemory,Key,MemoryError,params,MAX_CONVERSATION_SUMMARY};
use std::collections::BTreeSet;
use rusqlite::OptionalExtension;

pub(super) const PRIMARY_ROWS:usize=48;
pub(super) const PRIMARY_BYTES:usize=64*1024;
const PRIMARY_KEEP:usize=12;
const PRIMARY_BATCH:usize=8;
pub(super) const ARCHIVE_ROWS:usize=40;
pub(super) const ARCHIVE_BYTES:usize=64*1024;
const ARCHIVE_KEEP:usize=4;
const ARCHIVE_BATCH:usize=4;
const DAY:i64=86_400;
const MAX_LEVEL:u8=8;

pub(super) const SCHEMA:&str="
 CREATE TABLE IF NOT EXISTS local_conversation_cursor(
   persona TEXT NOT NULL,principal TEXT NOT NULL CHECK(principal='desktop-owner'),bucket TEXT NOT NULL CHECK(bucket='desktop'),
   session TEXT NOT NULL, PRIMARY KEY(persona,principal,bucket),
   FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
 ) WITHOUT ROWID;
 CREATE TABLE IF NOT EXISTS local_conversation_archive(
   id INTEGER PRIMARY KEY AUTOINCREMENT, persona TEXT NOT NULL,principal TEXT NOT NULL CHECK(principal='desktop-owner'),
   bucket TEXT NOT NULL CHECK(bucket='desktop'), summary TEXT NOT NULL, covered INTEGER NOT NULL CHECK(covered>0),
   sessions INTEGER NOT NULL CHECK(sessions>0), first_at INTEGER NOT NULL,last_at INTEGER NOT NULL CHECK(last_at>=first_at),
   level INTEGER NOT NULL CHECK(level BETWEEN 1 AND 8),
   FOREIGN KEY(persona,principal,bucket) REFERENCES consent(persona,principal,bucket) ON DELETE CASCADE
 );
 CREATE INDEX IF NOT EXISTS local_conversation_archive_owner ON local_conversation_archive(persona,principal,bucket,last_at,id);";

pub(super) fn set_cursor(db:&Connection,k:&Key,session:&str)->Result<(),MemoryError>{
    db.execute("INSERT INTO local_conversation_cursor(persona,principal,bucket,session) VALUES(?1,?2,?3,?4)
      ON CONFLICT(persona,principal,bucket) DO UPDATE SET session=excluded.session",params![k.persona,k.principal,k.bucket,session])?;Ok(())
}
/// A delayed semantic worker cannot recreate an already compacted/deleted call.
/// Only a currently present primary row, or the latest native call ticket, may
/// write. This requires just one cursor per character, not unbounded tombstones.
pub(super) fn can_write(db:&Connection,k:&Key,session:&str)->Result<bool,MemoryError>{
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3 AND session=?4)
        OR EXISTS(SELECT 1 FROM local_conversation_cursor WHERE persona=?1 AND principal=?2 AND bucket=?3 AND session=?4)",params![k.persona,k.principal,k.bucket,session],|r|r.get(0))?)
}
pub(super) fn clear_archive(db:&Connection,k:&Key)->Result<usize,MemoryError>{
    db.execute("DELETE FROM local_conversation_cursor WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?;
    Ok(db.execute("DELETE FROM local_conversation_archive WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket])?)
}
fn primary(db:&Connection,k:&Key)->Result<Vec<ConversationMemory>,MemoryError>{
    let mut q=db.prepare("SELECT session,summary,covered,updated_at,semantic,first_at FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3 ORDER BY updated_at,session")?;
    let rows=q.query_map(params![k.persona,k.principal,k.bucket],|r|{let at=r.get(3)?;Ok(ConversationMemory{session:r.get(0)?,summary:r.get(1)?,covered:r.get(2)?,updated_at:at,semantic:r.get(4)?,archive_level:0,sessions:1,first_at:{let first:i64=r.get(5)?;if first>0{first.min(at)}else{at}},last_at:at})})?;
    Ok(rows.collect::<Result<Vec<_>,_>>()?)
}
fn archive(db:&Connection,k:&Key)->Result<Vec<ConversationMemory>,MemoryError>{
    let mut q=db.prepare("SELECT id,summary,covered,sessions,first_at,last_at,level FROM local_conversation_archive WHERE persona=?1 AND principal=?2 AND bucket=?3 ORDER BY last_at,id")?;
    let rows=q.query_map(params![k.persona,k.principal,k.bucket],|r|{let id:i64=r.get(0)?;let last_at=r.get(5)?;Ok(ConversationMemory{session:format!("archive-{id}"),summary:r.get(1)?,covered:r.get(2)?,sessions:r.get(3)?,first_at:r.get(4)?,last_at,updated_at:last_at,archive_level:r.get(6)?,semantic:false})})?;
    Ok(rows.collect::<Result<Vec<_>,_>>()?)
}
pub(super) fn all(db:&Connection,k:&Key)->Result<Vec<ConversationMemory>,MemoryError>{
    let mut a=primary(db,k)?;a.reverse();let mut b=archive(db,k)?;b.reverse();a.extend(b);Ok(a)
}
fn bytes(rows:&[ConversationMemory])->usize{rows.iter().map(|row|row.summary.len()).sum()}
fn bounded_head(s:&str,n:usize)->&str{let end=s.char_indices().map(|(i,_)|i).chain(std::iter::once(s.len())).take_while(|i|*i<=n).last().unwrap_or(0);&s[..end]}
fn bounded_tail(s:&str,n:usize)->&str{let start=s.char_indices().map(|(i,_)|i).chain(std::iter::once(s.len())).find(|i|s.len()-i<=n).unwrap_or(s.len());&s[start..]}
/// Extractive compression is intentionally labeled, not presented as a perfect
/// semantic memory. Allocate a fair excerpt to every contributing group.
fn combine(rows:&[ConversationMemory],sessions:usize)->String{
    let mut result=format!("Compressed history of {sessions} calls (selective excerpts): ");
    let budget=MAX_CONVERSATION_SUMMARY.saturating_sub(result.len()).saturating_sub(rows.len()*3)/rows.len().max(1);
    for (i,row) in rows.iter().enumerate(){
        if i>0{result.push_str(" | ");}
        let plain=row.summary.strip_prefix("Compressed history of ").and_then(|v|v.split_once(": ").map(|(_,text)|text)).unwrap_or(&row.summary);
        if plain.len()<=budget{result.push_str(plain);}else{
            let head=budget.saturating_sub(5)*2/3;let tail=budget.saturating_sub(5)-head;
            result.push_str(bounded_head(plain,head));result.push_str(" ... ");result.push_str(bounded_tail(plain,tail));
        }
    }
    result
}
fn archive_id(session:&str)->Result<i64,MemoryError>{session.strip_prefix("archive-").and_then(|s|s.parse::<i64>().ok()).filter(|n|*n>0).ok_or(MemoryError::InvalidInput)}
fn insert_group(db:&Connection,k:&Key,rows:&[ConversationMemory],level:u8)->Result<(),MemoryError>{
    if rows.len()<2||level==0||level>MAX_LEVEL{return Err(MemoryError::InvalidInput)}
    let sessions=rows.iter().try_fold(0usize,|sum,r|sum.checked_add(r.sessions)).ok_or(MemoryError::Capacity)?;
    let covered=rows.iter().try_fold(0usize,|sum,r|sum.checked_add(r.covered)).ok_or(MemoryError::Capacity)?;
    let first=rows.iter().map(|r|r.first_at).min().ok_or(MemoryError::InvalidInput)?;
    let last=rows.iter().map(|r|r.last_at).max().ok_or(MemoryError::InvalidInput)?;
    let summary=combine(rows,sessions);
    if summary.is_empty()||summary.len()>MAX_CONVERSATION_SUMMARY{return Err(MemoryError::Capacity)}
    db.execute("INSERT INTO local_conversation_archive(persona,principal,bucket,summary,covered,sessions,first_at,last_at,level) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![k.persona,k.principal,k.bucket,summary,covered,sessions,first,last,level])?;
    // Deletion follows insertion under the caller's immediate transaction. Any
    // failure rolls the entire replacement back, never loses a source row.
    for row in rows{
        let changed=if row.archive_level==0{
            db.execute("DELETE FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3 AND session=?4",params![k.persona,k.principal,k.bucket,row.session])?
        }else{
            db.execute("DELETE FROM local_conversation_archive WHERE persona=?1 AND principal=?2 AND bucket=?3 AND id=?4",params![k.persona,k.principal,k.bucket,archive_id(&row.session)?])?
        };
        if changed!=1{return Err(MemoryError::Unavailable)}
    }
    Ok(())
}
fn promote_age(level:u8)->i64 {match level{1=>30*DAY,2=>90*DAY,3=>365*DAY,4=>730*DAY,_=>1460*DAY}}
/// Recent primary rows remain detailed; pressure is evaluated on actual bytes
/// AND count, independently of elapsed time. Age permits broader grouping
/// without requiring fixed day/week/month/year boundaries.
pub(super) fn compact(db:&Connection,k:&Key,protected:&str,now:i64)->Result<(),MemoryError>{
    let cursor:Option<String>=db.query_row("SELECT session FROM local_conversation_cursor WHERE persona=?1 AND principal=?2 AND bucket=?3",params![k.persona,k.principal,k.bucket],|r|r.get(0)).optional()?;
    loop{
        let rows=primary(db,k)?;let pressure=rows.len()>PRIMARY_ROWS||bytes(&rows)>PRIMARY_BYTES;
        let candidates=rows[..rows.len().saturating_sub(PRIMARY_KEEP)].iter().filter(|r|r.session!=protected&&cursor.as_ref()!=Some(&r.session));
        let group=candidates.filter(|r|pressure||now.saturating_sub(r.last_at)>=7*DAY).take(PRIMARY_BATCH).cloned().collect::<Vec<_>>();
        if group.len()<2 {if pressure{return Err(MemoryError::Capacity)}break;}
        insert_group(db,k,&group,1)?;
    }
    loop{
        let rows=archive(db,k)?;let pressure=rows.len()>ARCHIVE_ROWS||bytes(&rows)>ARCHIVE_BYTES;
        let old=&rows[..rows.len().saturating_sub(ARCHIVE_KEEP)];
        // Prefer peers of the same scale; under pressure permit mixed group
        // promotion if no peer group can be formed.
        let mut group=Vec::new();
        for first in old{
            if !pressure&&(first.archive_level>=MAX_LEVEL||now.saturating_sub(first.last_at)<promote_age(first.archive_level)){continue;}
            let peers=old.iter().filter(|r|r.archive_level==first.archive_level&&(pressure||now.saturating_sub(r.last_at)>=promote_age(r.archive_level))).take(ARCHIVE_BATCH).cloned().collect::<Vec<_>>();
            if peers.len()>=if pressure{2}else{ARCHIVE_BATCH}{group=peers;break;}
        }
        if group.len()<2&&pressure{group=old.iter().take(ARCHIVE_BATCH).cloned().collect();}
        if group.len()<2{if pressure{return Err(MemoryError::Capacity)}break;}
        let next=group.iter().map(|r|r.archive_level).max().unwrap_or(1).saturating_add(1).min(MAX_LEVEL);
        insert_group(db,k,&group,next)?;
    }
    Ok(())
}
pub(super) fn forget(db:&Connection,k:&Key,session:&str)->Result<bool,MemoryError>{
    let changed=if session.starts_with("archive-"){
        db.execute("DELETE FROM local_conversation_archive WHERE persona=?1 AND principal=?2 AND bucket=?3 AND id=?4",params![k.persona,k.principal,k.bucket,archive_id(session)?])?
    }else{
        db.execute("DELETE FROM local_conversation_summaries WHERE persona=?1 AND principal=?2 AND bucket=?3 AND session=?4",params![k.persona,k.principal,k.bucket,session])?
    };Ok(changed!=0)
}
fn terms(s:&str)->BTreeSet<String>{
    const COMMON:&[&str]=&["about","what","which","when","where","that","this","with","have","from","tell","could","would","should","your","please","remember","recall","memory","conversation","thing","things","something","discussed","anything","everything","information","details","different","program","probably","actually","dettagli","informazioni","qualcosa","qualsiasi","programma","differente","semplicemente","parlato","parlare","ricordi","ricorda","ricordami","memoria","conversazione","quello","questa","questo","quale","quali","cosa","come","dove","quando","anche","ancora","prima","dopo","della","delle","degli","dello","dalle","dalla","delle","sono","siamo","stato","stata","fatto","fare","avere","potresti","sulla","sulle","sullo","sugli","perché","perche","molto","tutto","tutti","loro","nostro","vostro","sagt","über","diese","haben","erinnerst","gespräch","avec","dans","quoi","quelle","vous","nous","souvenir","conversation","sobre","cuando","donde","cual","recuerdas","conversación"];
    s.split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>=4).map(str::to_lowercase).filter(|w|!COMMON.contains(&w.as_str())).take(128).collect()
}
fn explicit_recall(s:&str)->bool{
    let lower=s.to_lowercase();["remember","recall","what did we","previous call","in the past","ricord","in passato","abbiamo parlato","avevo detto","conversazione precedente","erinner","souviens","recuerd"].iter().any(|needle|lower.contains(needle))
}
pub(super) fn recall(rows:Vec<ConversationMemory>,current:&str,request:&str)->Vec<ConversationMemory>{
    let query=terms(request);let explicit=explicit_recall(request);
    let mut primary=Vec::new();let mut archived=Vec::new();
    for row in rows.into_iter().filter(|r|r.session!=current){
        let words=terms(&row.summary);let mut overlap=query.intersection(&words);let score=overlap.clone().count();
        let distinctive=overlap.any(|w|w.chars().count()>=7);
        if row.archive_level==0{primary.push((score,row));}
        else if explicit||score>=2||distinctive{archived.push((score,row));}
    }
    let rank=|a:&(usize,ConversationMemory)| (std::cmp::Reverse(a.0),std::cmp::Reverse(a.1.last_at));
    primary.sort_by_key(rank);archived.sort_by_key(rank);
    // Secondary is never routine context. At most one qualified archive group
    // shares the same total three-record prompt budget.
    let secondary=archived.into_iter().next();let count=if secondary.is_some(){2}else{3};
    let mut result=primary.into_iter().take(count).map(|(_,r)|r).collect::<Vec<_>>();
    if let Some((_,row))=secondary{result.push(row)}result
}