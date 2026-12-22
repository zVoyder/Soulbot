//! In-session history is never evicted. Only bounded excerpts enter a model
//! context, and only a bounded summary can leave RAM for owner-local Memory.
use crate::ChatMessage;
use std::collections::BTreeSet;

const CONTEXT_CHARS:usize=3000;
const RECENT_CHARS:usize=1800;
const RELEVANT_CHARS:usize=650;
const SUMMARY_BYTES:usize=1800;
const COMPACT_DELTA_CHARS:usize=1200;
const SEMANTIC_INPUT_CHARS:usize=4500;

#[derive(Clone,Debug)]
pub struct ConversationCheckpoint {
    pub covered:usize,
    pub summary:String,
    pub semantic_input:String,
}
#[derive(Default)]
pub(crate) struct ConversationHistory {
    pub messages:Vec<ChatMessage>,
    covered:usize,
    rolling:String,
}
fn clip(value:&str,chars:usize)->String {value.chars().take(chars).collect()}
fn bounded_bytes(value:&str,max:usize)->String {
    let mut out=String::new();
    for c in value.chars(){if out.len()+c.len_utf8()>max{break;} out.push(c)}
    out
}
fn clean(value:&str)->String{value.split(|c:char|c.is_whitespace()||c.is_control()).filter(|w|!w.is_empty()).collect::<Vec<_>>().join(" ")}
fn words(value:&str)->BTreeSet<String>{
    value.split(|c:char|!c.is_alphanumeric()).filter(|w|w.chars().count()>=3)
        .map(str::to_lowercase).filter(|w|!matches!(w.as_str(),"the"|"and"|"that"|"what"|"with"|"was"|"you"|"this"|"have"|"sono"|"come"|"che"|"per"|"con"|"una"|"del"|"della"|"quale"|"cosa"|"ricordi"|"quando"|"tutto"))
        .collect()
}
/// Only exclude unmistakable standalone small-talk fillers from durable
/// memory. Short answers such as "yes", "no", "tomorrow" can carry decisions
/// and must remain. Full live messages are untouched.
fn durable_content(message:&ChatMessage)->bool{
    let normalized=message.content.to_lowercase().chars().map(|c|if c.is_alphanumeric(){c}else{' '}).collect::<String>();
    let text=normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    !text.is_empty()&&!matches!(text.as_str(),"um"|"uh"|"erm"|"eh"|"mmm"|"mhm"|"hmm"|"uh huh"|"ciao"|"ciao ciao"|"ehi"|"hello"|"hi"|"hey"|"bonjour"|"salut"|"hola"|"hallo"|"buongiorno"|"buonasera")
}

fn evidence(message:&ChatMessage,max:usize)->String {
    let label=if message.role=="user"{"User"}else{"Assistant"};
    format!("{label}: {}",clip(&clean(&message.content),max))
}
fn relevant_evidence(message:&ChatMessage,query:&BTreeSet<String>,max:usize)->String{
    let clean=clean(&message.content);
    let chars:Vec<char>=clean.chars().collect();
    if chars.len()<=max{return evidence(message,max);}
    // Match actual original-word positions rather than using byte offsets in
    // lowercased Unicode; older facts can occur anywhere in a long utterance.
    let mut best=None;
    let mut word=String::new();let mut start=0;
    for (i,c) in chars.iter().copied().chain(std::iter::once(' ')).enumerate(){
        if c.is_alphanumeric(){if word.is_empty(){start=i;}word.push(c);}
        else if !word.is_empty(){
            if query.contains(&word.to_lowercase()){best=Some(start);break;}
            word.clear();
        }
    }
    let at=best.unwrap_or(0);
    let from=at.saturating_sub(max/3).min(chars.len().saturating_sub(max));
    let excerpt:String=chars[from..(from+max).min(chars.len())].iter().collect();
    let role=if message.role=="user"{"User"}else{"Assistant"};
    format!("{role}: {}{excerpt}{}",if from>0{"…"}else{""},if from+max<chars.len(){"…"}else{""})
}
impl ConversationHistory {
    /// Return recent dialogue and quoted relevant older context. Do not copy
    /// an entire unbounded session into the model, or drop its original turns.
    pub fn context(&self,request:&str,exclude_last:bool)->(Vec<ChatMessage>,String){
        let end=self.messages.len().saturating_sub(usize::from(exclude_last));
        let prior=&self.messages[..end];
        let mut recent=Vec::new();let mut used=0;let mut boundary=prior.len();let mut clipped=BTreeSet::new();
        for (i,msg) in prior.iter().enumerate().rev(){
            if used>=RECENT_CHARS{break;}
            let available=RECENT_CHARS-used;
            let cap=available.min(900);
            let len=msg.content.chars().count();
            let content=if len>cap&&cap>20{
                clipped.insert(i);
                let half=(cap-1)/2;
                let start:String=msg.content.chars().take(half).collect();
                let end:String=msg.content.chars().rev().take(cap-half-1).collect::<Vec<_>>().into_iter().rev().collect();
                format!("{start}…{end}")
            }else{clip(&msg.content,cap)};
            used+=content.chars().count();
            recent.push(ChatMessage{role:msg.role,content});boundary=i;
        }
        recent.reverse();
        let query=words(request); let mut ranked=prior.iter().enumerate().filter(|(i,_)|*i<boundary||clipped.contains(i)).filter_map(|(i,m)|{
            let score=words(&m.content).intersection(&query).count();(score>0).then_some((score,i,m))
        }).collect::<Vec<_>>();
        ranked.sort_by_key(|(score,i,_)|(std::cmp::Reverse(*score),std::cmp::Reverse(*i)));
        let mut older=String::new();
        for (_,_,message) in ranked.into_iter().take(5){
            let remain=RELEVANT_CHARS.saturating_sub(older.chars().count());if remain<40{break;}
            older.push_str(&format!("\n{:?}",clip(&relevant_evidence(message,&query,225),remain-4)));
        }
        if boundary>0&&!self.rolling.is_empty(){older.push_str(&format!("\nEarlier session summary: {:?}",clip(&self.rolling,450)));}
        (recent,clip(&older,CONTEXT_CHARS.saturating_sub(RECENT_CHARS)))
    }
    /// Each checkpoint covers every new finalized message in order. The
    /// fallback is deliberately extractive and bounded, not a purported perfect
    /// semantic account; the local model may refine the final summary later.
    pub fn checkpoint(&mut self,exclude_pending_assistant:bool,finalize:bool)->Option<ConversationCheckpoint>{
        let end=self.messages.len().saturating_sub(usize::from(exclude_pending_assistant));
        if end==0{return None;}
        let covered=self.covered.min(end);
        let all_chars=self.messages[..end].iter().map(|m|m.content.chars().count()).sum::<usize>();
        let fresh_chars=self.messages[covered..end].iter().map(|m|m.content.chars().count()).sum::<usize>();
        if !finalize&&(all_chars<=CONTEXT_CHARS||end==covered||(covered>0&&fresh_chars<COMPACT_DELTA_CHARS&&end-covered<8)){return None;}
        let previous=self.rolling.clone();
        let mut fresh=String::new();
        let new=self.messages[covered..end].iter().filter(|message|durable_content(message)).collect::<Vec<_>>();
        if new.is_empty()&&self.rolling.is_empty(){self.covered=end;return None;}
        // Sample all newly covered exchanges fairly rather than summarizing
        // only the last turn. Full originals remain available in RAM.
        let budget=if previous.is_empty(){1550}else{1000};
        let samples=new.len().min(10);
        let each=(budget/samples.max(1)).saturating_sub(14).clamp(30,180);
        for i in 0..samples {
            // Evenly distributed excerpts preserve early and late topics even
            // when a single checkpoint spans many exchanges.
            let index=if samples<2{0}else{i*(new.len()-1)/(samples-1)};
            let line=bounded_bytes(&evidence(&new[index],each),each+12);
            if fresh.len()+line.len()+2>budget{break;}
            if !fresh.is_empty(){fresh.push_str("; ");}fresh.push_str(&line);
        }
        if !fresh.is_empty(){
            let old=bounded_bytes(&previous,SUMMARY_BYTES.saturating_sub(fresh.len()+4));
            self.rolling=if old.is_empty(){fresh.clone()}else{format!("{old}; {fresh}")};
        }
        self.covered=end;
        let mut semantic=String::new();
        if !previous.is_empty(){semantic.push_str("Previous extractive summary: ");semantic.push_str(&clip(&previous,1300));semantic.push('\n');}
        let raw_budget=SEMANTIC_INPUT_CHARS.saturating_sub(semantic.chars().count());
        // When closing a short call all finalized messages fit. For long calls,
        // the rolling summary and newest exchanges are the bounded model input.
        let mut excerpts=Vec::new();let mut remaining=raw_budget;
        for m in self.messages[..end].iter().rev().filter(|message|durable_content(message)){if remaining<40{break;}let line=clip(&evidence(m,800),remaining-1);remaining=remaining.saturating_sub(line.chars().count()+1);excerpts.push(line);}
        excerpts.reverse();semantic.push_str(&excerpts.join("\n"));
        Some(ConversationCheckpoint{covered:end,summary:bounded_bytes(&self.rolling,SUMMARY_BYTES),semantic_input:semantic})
    }
    pub fn clear(&mut self){*self=Self::default();}
}

#[cfg(test)]
mod tests{
    use super::*;
    fn msg(role:&'static str,content:String)->ChatMessage{ChatMessage{role,content}}
    #[test]fn retains_full_history_and_recalls_relevant_old_detail(){
        let mut h=ConversationHistory::default();h.messages.push(msg("user","My project codename is Starforge.".into()));
        for _ in 0..24 {h.messages.push(msg("assistant","Another dialogue ".repeat(90)));}
        let (recent,older)=h.context("What was Starforge?",false);assert!(older.contains("Starforge"));
        assert_eq!(h.messages.len(),25);assert!(recent.iter().map(|m|m.content.chars().count()).sum::<usize>()<=RECENT_CHARS);
        let first=h.checkpoint(false,false).unwrap();assert_eq!(first.covered,25);assert!(!first.summary.is_empty());
        assert!(h.checkpoint(false,false).is_none());h.messages.push(msg("user","New final statement".into()));
        h.messages.push(msg("assistant","Unplayed response".into()));let last=h.checkpoint(true,true).unwrap();
        assert_eq!(last.covered,26);assert!(last.semantic_input.contains("New final statement"));assert!(!last.semantic_input.contains("Unplayed response"));
    }
    #[test]fn old_fact_deep_inside_long_message_remains_retrievable(){
        let mut h=ConversationHistory::default();
        h.messages.push(msg("user",format!("{} The codename is Starforge. {}", "Filler words ".repeat(100),"More unrelated information ".repeat(100))));
        let (_,older)=h.context("What was the codename?",false);
        assert!(older.contains("Starforge"));
        assert_eq!(h.messages.len(),1);
    }
    #[test]fn memory_trims_only_obvious_fillers_not_decisions_or_live_context(){
        let mut h=ConversationHistory::default();
        for word in ["Ciao","Mhm","Eh","Ci vediamo alle 15","Sì"]{h.messages.push(msg("user",word.into()));}
        let result=h.checkpoint(false,true).unwrap();
        assert_eq!(h.messages.len(),5);
        assert!(result.semantic_input.contains("Ci vediamo alle 15"));
        assert!(result.semantic_input.contains("Sì"));
        assert!(!result.semantic_input.contains("Mhm"));
        let mut chatter=ConversationHistory::default();chatter.messages.push(msg("user","Ciao".into()));
        assert!(chatter.checkpoint(false,true).is_none());
    }
    #[test]fn empty_session_and_short_context_do_not_persist_until_close(){
        let mut h=ConversationHistory::default();assert!(h.checkpoint(false,true).is_none());
        h.messages.push(msg("user","Quick chat".into()));assert!(h.checkpoint(false,false).is_none());
        assert!(h.checkpoint(false,true).unwrap().summary.contains("Quick chat"));
    }
}