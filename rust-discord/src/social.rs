//! Conservative, transient voice-room social policy. No private memory,
//! account names, transcripts, voiceprints or model inference enter this state.
use soulbot_core::discord::{Snowflake,VoiceRoute};
use std::{collections::{BTreeMap,BTreeSet},time::{Duration,Instant}};

// Verified human membership is independent of the much smaller rolling
// transcript/ASR queue. Keep group semantics in ordinary large voice rooms;
// beyond this ceiling, unknown membership permits explicit speaker-only turns.
pub(crate) const MAX_VERIFIED_HUMANS:usize=64;
const MAX_KNOWN:usize=256;
const QUIET:Duration=Duration::from_millis(800);
const JOIN_WINDOW:Duration=Duration::from_secs(35);
const ROOM_COOLDOWN:Duration=Duration::from_secs(30);
const PERSON_COOLDOWN:Duration=Duration::from_secs(90);

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum GreetingKind {Introduction,WelcomeBack}
#[derive(Clone,Debug)]
pub(crate) struct GreetingTicket {
    pub route:VoiceRoute,
    pub members:BTreeSet<Snowflake>,
    pub kind:GreetingKind,
    epoch:u64,
}
impl GreetingTicket {
    pub(crate) fn group_epoch(&self)->Option<u64>{(self.members.len()>1).then_some(self.epoch)}
}
struct Room {
    route:VoiceRoute,
    members:Option<BTreeSet<Snowflake>>,
    greeted:BTreeSet<Snowflake>,
    pending:BTreeSet<Snowflake>,
    changed:Instant,
    activity:Instant,
    epoch:u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct QuietGroup {
    pub epoch: u64,
    activity: Instant,
}
const GROUP_QUIET: Duration = Duration::from_millis(350);

#[derive(Default)]
pub(crate) struct SocialState {
    room:Option<Room>,
    // Session-only first-contact marker. A user's explicit opt-out deletes it.
    known:BTreeMap<Snowflake,Instant>,
    last_greeting:Option<Instant>,
    last_target:BTreeMap<Snowflake,Instant>,
}
impl SocialState {
    pub fn clear_room(&mut self){self.room=None;}
    pub fn observe(&mut self,route:VoiceRoute,members:Option<BTreeSet<Snowflake>>,now:Instant){
        let members=members.filter(|set|!set.is_empty()&&set.len()<=MAX_VERIFIED_HUMANS&&!set.contains(&0));
        if self.room.as_ref().is_none_or(|r|r.route!=route){
            self.room=Some(Room{route,pending:members.clone().unwrap_or_default(),members,greeted:BTreeSet::new(),changed:now,activity:now,epoch:1});
            return;
        }
        let room=self.room.as_mut().unwrap();
        if room.members==members{return;}
        let previous=room.members.take();
        room.pending.retain(|id|members.as_ref().is_some_and(|m|m.contains(id)));
        // A participant already greeted in this route never receives another
        // greeting just because their voice state briefly disconnects.
        if let Some(set)=members.as_ref(){
            if let Some(previous)=previous.as_ref(){
                for id in set.difference(previous){if !room.greeted.contains(id){room.pending.insert(*id);}}
            }else{
                // A transient cache/roster miss is not a permanent denial
                // for verified, consented newcomers. The greeted set still
                // prevents repeated openings in the same route.
                room.pending.extend(set.iter().filter(|id|!room.greeted.contains(id)).copied());
            }
        }else{room.pending.clear();}
        // Unconsented changes within an already-verified group do not
        // invalidate the consenting participants' conversation. Session
        // consent changes explicitly invalidate scopes. Any unknown or
        // solo/group boundary still changes the epoch.
        let both_groups=previous.as_ref().is_some_and(|set|set.len()>=2)&&members.as_ref().is_some_and(|set|set.len()>=2);
        room.members=members;room.changed=now;room.activity=now;
        if !both_groups{room.epoch=room.epoch.saturating_add(1);}
    }
    // Uses speaking/activity metadata only; no unconsented audio is inspected.
    pub fn activity(&mut self,route:VoiceRoute,now:Instant){
        if let Some(room)=self.room.as_mut().filter(|r|r.route==route){room.activity=now;}
    }
    pub fn mark_known(&mut self,account:Snowflake,now:Instant){
        if account==0{return;}
        if !self.known.contains_key(&account)&&self.known.len()>=MAX_KNOWN{
            if let Some(old)=self.known.iter().min_by_key(|(_,time)|*time).map(|(&id,_)|id){self.known.remove(&old);}
        }
        self.known.insert(account,now);
    }
    pub fn forget(&mut self,account:Snowflake){
        self.known.remove(&account);self.last_target.remove(&account);
        // If a familiarity preference was revoked during a queued greeting,
        // invalidate that ticket as well as the cached marker.
        if let Some(room)=self.room.as_mut().filter(|r|r.members.as_ref().is_some_and(|m|m.contains(&account))){
            room.epoch=room.epoch.saturating_add(1);
        }
    }
    /// Consent can be restored or granted well after the original join.
    /// Start a fresh quiet window for a verified, not-yet-greeted member,
    /// without allowing repeated openings after a rejoin or revoked grant.
    pub fn consent_activated(&mut self,route:VoiceRoute,account:Snowflake,now:Instant){
        let Some(room)=self.room.as_mut().filter(|r|r.route==route&&r.members.as_ref().is_some_and(|members|members.contains(&account)))else{return;};
        if !room.greeted.contains(&account){
            room.pending.insert(account);
            room.changed=now;
        }
    }

    pub fn completed_turn(&mut self,route:VoiceRoute,account:Snowflake){
        if let Some(room)=self.room.as_mut().filter(|room|room.route==route){
            room.pending.remove(&account);room.greeted.insert(account);
        }
    }

    pub fn invalidate_scope(&mut self, route: VoiceRoute) {
        if let Some(room) = self.room.as_mut().filter(|room| room.route == route) {
            room.epoch = room.epoch.saturating_add(1);
        }
    }

    pub fn solo_epoch(&self, route: VoiceRoute, account: Snowflake) -> Option<u64> {
        self.room.as_ref().filter(|room| room.route == route &&
            room.members.as_ref().is_some_and(|members| members.len() == 1 && members.contains(&account)))
            .map(|room| room.epoch)
    }
    pub fn group_epoch(&self, route: VoiceRoute, account: Snowflake) -> Option<u64> {
        self.room.as_ref().filter(|room| room.route == route &&
            room.members.as_ref().is_some_and(|members| members.len() >= 2 && members.contains(&account)))
            .map(|room| room.epoch)
    }

    pub fn consented_group_epoch(&self,route:VoiceRoute,account:Snowflake,consented:&BTreeSet<Snowflake>)->Option<u64>{
        let room=self.room.as_ref()?;
        let epoch=self.group_epoch(route,account)?;
        (consented.contains(&account)&&room.members.as_ref().is_some_and(|members|members.is_superset(consented))).then_some(epoch)
    }
    pub fn group_ticket(&self,route:VoiceRoute,account:Snowflake,consented:&BTreeSet<Snowflake>)->Option<QuietGroup>{
        let epoch=self.consented_group_epoch(route,account,consented)?;
        Some(QuietGroup{epoch,activity:self.room.as_ref()?.activity})
    }
    pub fn quiet_group(&self, route: VoiceRoute, account: Snowflake,
        consented: &BTreeSet<Snowflake>, now: Instant) -> Option<QuietGroup> {
        let room = self.room.as_ref()?;
        let epoch = self.consented_group_epoch(route,account,consented)?;
        if
            now.saturating_duration_since(room.activity) < GROUP_QUIET ||
            now.saturating_duration_since(room.changed) < GROUP_QUIET {
            return None;
        }
        Some(QuietGroup{epoch,activity:room.activity})
    }

    pub fn single_member(&self,route:VoiceRoute,account:Snowflake)->bool{
        self.room.as_ref().is_some_and(|r|r.route==route&&r.members.as_ref().is_some_and(|m|m.len()==1&&m.contains(&account)))
    }
    pub fn reserve(&mut self,now:Instant,consented:&BTreeSet<Snowflake>)->Option<GreetingTicket>{
        let room=self.room.as_mut()?;
        let members=room.members.as_ref()?;
        if now.saturating_duration_since(room.changed)>JOIN_WINDOW {room.pending.clear();return None;}
        if room.greeted.len().saturating_add(room.pending.len())>MAX_KNOWN{
            room.pending.clear();return None;
        }
        if room.pending.is_empty()||consented.is_empty()||!members.is_superset(consented)||
            now.saturating_duration_since(room.activity)<QUIET||
            now.saturating_duration_since(room.changed)<QUIET||
            self.last_greeting.is_some_and(|t|now.saturating_duration_since(t)<ROOM_COOLDOWN){
            return None;
        }
        let targets=room.pending.iter().copied().filter(|id|consented.contains(id)).filter(|id|
            self.last_target.get(id).is_none_or(|t|now.saturating_duration_since(*t)>=PERSON_COOLDOWN))
            .collect::<BTreeSet<_>>();
        if targets.is_empty(){return None;}
        let kind=if targets.iter().all(|id|self.known.contains_key(id)){GreetingKind::WelcomeBack}else{GreetingKind::Introduction};
        // Reserve once (even if speech later interrupts synthesis). No delayed
        // retries or repeated greetings after a failed/aborted greeting.
        room.greeted.extend(targets.iter().copied());
        room.pending.retain(|id|!targets.contains(id));
        self.last_greeting=Some(now);
        self.last_target.retain(|_,time|now.saturating_duration_since(*time)<PERSON_COOLDOWN);
        for id in &targets{self.last_target.insert(*id,now);}
        Some(GreetingTicket{route:room.route,members:consented.clone(),kind,epoch:room.epoch})
    }
    pub fn allowed(&self,ticket:&GreetingTicket,consented:&BTreeSet<Snowflake>)->bool{
        self.room.as_ref().is_some_and(|room|room.route==ticket.route&&room.epoch==ticket.epoch&&
            room.members.as_ref().is_some_and(|members|members.is_superset(&ticket.members))&&consented==&ticket.members)
    }
}

fn tokens(value:&str)->Vec<String>{
    value.split(|c:char|!c.is_alphanumeric()).filter(|s|!s.is_empty()).map(str::to_lowercase).collect()
}

pub(crate) fn exact_address(name:&str,phrase:&str)->bool{
    let wanted=tokens(name);let words=tokens(phrase);
    if wanted.is_empty(){return false;}
    let offset=usize::from(words.first().is_some_and(|s|matches!(s.as_str(),"hey"|"hi"|"hello"|"ciao"|"ehi"|"ok"|"salve")));
    words.get(offset..).is_some_and(|tail|tail.starts_with(&wanted))
}
// A narrow spelling accommodation for Italian ASR of an English display
// name (e.g. Souly -> Soli/Suli). The caller still requires a genuine
// direct request and rejects a collision with a consenting human alias.
fn near_pronunciation(wanted:&str,heard:&str)->bool{
    if !(4..=12).contains(&wanted.chars().count())||!wanted.ends_with('y')||!wanted.contains("ou"){return false;}
    let base=wanted.strip_suffix('y').unwrap_or(wanted);
    ["o","u"].into_iter().any(|v|format!("{}i",base.replacen("ou",v,1))==heard)
}
fn near_name(wanted:&str,heard:&str)->bool{
    if near_pronunciation(wanted,heard){return true;}
    let a=wanted.chars().collect::<Vec<_>>();let b=heard.chars().collect::<Vec<_>>();
    if a.len()<4||b.len()<3||a.len().abs_diff(b.len())>1||a.first()!=b.first(){return false;}
    if a.len()==b.len(){return a.iter().zip(&b).filter(|(x,y)|x!=y).count()==1;}
    let (long,short)=if a.len()>b.len(){(&a,&b)}else{(&b,&a)};
    (0..long.len()).any(|skip|long.iter().enumerate().filter(|(i,_)|*i!=skip).map(|(_,x)|x).eq(short.iter()))
}

/// A bare name is a wake word. A name in reported speech is not. Accept a
/// greeting prefix, explicit vocative punctuation, or a direct question after
/// the exact full name, not a substring or incidental third-person reference.
pub(crate) fn addressed(name:&str,phrase:&str)->bool{
    let wanted=tokens(name);
    if wanted.is_empty(){return false;}
    let words=tokens(phrase);
    let greeting=words.first().is_some_and(|s|matches!(s.as_str(),"hey"|"hi"|"hello"|"ciao"|"ehi"|"ok"|"salve"));
    let offset=usize::from(greeting);
    let exact=words.get(offset..).is_some_and(|tail|tail.starts_with(&wanted));
    // Allow one transcription substitution/insertion/deletion only alongside
    // an explicit request; a near-name alone never wakes the bot.
    let near=!exact&&wanted.len()==1&&words.get(offset).is_some_and(|heard|
        near_name(&wanted[0],heard))&&words.len()>offset+1;
    if !exact&&!near{return false;}
    let remaining=&words[offset+wanted.len()..];
    if remaining.is_empty(){return exact;}
    // Placing the name first (optionally after a greeting) with punctuation
    // is the usual vocative. "Hey Mario is here" is not a request.
    let normalized=phrase.trim_start().to_lowercase();
    let lowercase_name=name.to_lowercase();
    if exact&&normalized.find(&lowercase_name).and_then(|index|normalized.get(index+lowercase_name.len()..)).is_some_and(|tail|
        tail.starts_with([',',':','!','?','.'])){return true;}
    matches!(remaining[0].as_str(),"can"|"could"|"would"|"what"|"how"|"why"|"where"|"when"|"please"|"tell"|
        "puoi"|"potresti"|"come"|"cosa"|"che"|"perché"|"perche"|"dove"|"quando"|"dimmi"|"scrivi"|"manda"|"rispondi"|"ascolta"|"mutati"|"smutati"|"smetti"|"smettila"|"fermati"|"vai"|"esci"|"stop"|"mute"|"unmute"|"leave")||
        (remaining[0]=="mi"&&remaining.get(1).is_some_and(|word|matches!(word.as_str(),"senti"|"ascolti"|"dici"|"aiuti"|"puoi"|"potresti"|"spieghi")))
}

/// A configured full display name can also be addressed using its first
/// name, but a real consenting participant's exact name takes precedence.
pub(crate) fn addressed_with_labels(name:&str,phrase:&str,humans:&[String])->bool{
    let names=tokens(name);
    let known=addressed(name,phrase)||names.len()>1&&names[0].chars().count()>=3&&addressed(&names[0],phrase);
    known&&!humans.iter().any(|label|exact_address(label,phrase)||{
        let aliases=tokens(label);
        aliases.len()>1&&exact_address(&aliases[0],phrase)
    })
}

/// Only use this in an already established same-speaker reciprocal exchange
/// with an unambiguous room. Unaddressed assertions are not questions.
pub(crate) fn reciprocal(phrase:&str)->bool{
    let words=tokens(phrase);
    let Some(first)=words.first() else{return false};
    let direct=|word:&str|matches!(word,"what"|"how"|"why"|"where"|"when"|"can"|"could"|"would"|
        "come"|"cosa"|"perché"|"perche"|"dove"|"quando"|"puoi"|"potresti"|"dimmi"|"quanto");
    let continuation=matches!(first.as_str(),"and"|"also"|"then"|"e"|"anche"|"allora"|"quindi");
    (direct(first)&&words.len()>=2)||(continuation&&words.len()>=2&&
        (phrase.contains('?')||words.get(1).is_some_and(|word|direct(word))))

}

#[cfg(test)]
mod tests {
    use super::*;
    use soulbot_core::discord::{Channel,DiscordPolicy};
    fn route()->VoiceRoute{
        let channel=Channel{guild:1,channel:2};
        DiscordPolicy::new(0,1,[1],[channel]).join_voice(channel,1,true,true).unwrap()
    }
    fn ids(values:&[u64])->BTreeSet<u64>{values.iter().copied().collect()}
    #[test]
    fn explicit_names_and_reciprocal_context_are_conservative(){
        assert!(addressed("Mario Rossi","Ciao Mario Rossi, come va?"));
        assert!(addressed("Mario","Mario, puoi aiutarmi?"));
        assert!(addressed("Mario","Mario can you help"));
        assert!(!addressed("Mario","Mario is going home"));
        assert!(!addressed("Mario","Mario ha risposto"));
        assert!(!addressed("Mario","Mario mi ha risposto ieri"));
        assert!(addressed("Mario","Mario mi senti?"));
        assert!(addressed("Souly","Souli mi senti?"));
        assert!(addressed("Souly","Soli, mi senti?"));
        // Actual offline Windows CPU model output from public synthetic QA voice.
        assert!(addressed("Souly","Soli mi senti."));
        assert!(addressed("Souly","Souly, mi senti."));
        assert!(addressed("Souly","Suli puoi aiutarmi?"));
        assert!(!addressed("Souly","Soli Denis e Luca stanno parlando."));
        assert!(!addressed("Souly","Soli"));
        assert!(!addressed_with_labels("Souly","Soli, mi senti?",&["Soli".into()]));
        assert!(addressed_with_labels("Souly Rossi","Souli mi senti?",&["Denis".into(),"Luca".into()]));
        assert!(!addressed_with_labels("Souly Rossi","Souli mi senti?",&["Souli".into(),"Luca".into()]));
        assert!(!addressed_with_labels("Souly Rossi","Luca mi senti?",&["Luca".into()]));
        assert!(addressed_with_labels("Mario Rossi","Mario, come va?",&["Denis".into()]));
        assert!(!addressed("Souly","Souli"));
        assert!(!addressed("Mario","Marion ha detto qualcosa"));
        assert!(!addressed("Mario","Hey Mario is here"));
        assert!(!addressed("Mario","Marion is going home"));
        assert!(!addressed("Mario","Non ti ho chiamato, Mario"));
        assert!(reciprocal("E quanto costa?"));
        assert!(!reciprocal("Sto parlando con Luca."));
        assert!(!reciprocal("And then I went home."));
    }
    #[test]
    fn greetings_need_small_quiet_all_consented_room_and_dedup(){
        let now=Instant::now();let r=route();let mut social=SocialState::default();
        social.observe(r,Some(ids(&[1,2])),now);
        assert!(social.reserve(now+QUIET,&ids(&[])).is_none());
        social.activity(r,now+QUIET);
        assert!(social.reserve(now+QUIET,&ids(&[1,2])).is_none());
        let ticket=social.reserve(now+QUIET*2,&ids(&[1,2])).unwrap();
        assert_eq!(ticket.kind,GreetingKind::Introduction);
        assert!(social.allowed(&ticket,&ids(&[1,2])));
        assert!(!social.allowed(&ticket,&ids(&[1])));
        social.activity(r,now+QUIET*2+Duration::from_millis(1));
        // Audio activity alone does not interrupt an authorized greeting.
        assert!(social.allowed(&ticket,&ids(&[1,2])));
        assert!(social.reserve(now+ROOM_COOLDOWN,&ids(&[1,2])).is_none());
        social.observe(r,Some(ids(&[1,2,3,4])),now+ROOM_COOLDOWN);
        assert!(social.reserve(now+ROOM_COOLDOWN+QUIET,&ids(&[1,2,3,4])).is_none());
    }
    #[test]
    fn simulated_newcomer_greeting_ignores_refusing_bystanders(){
        for n in [2u64,4,8,12,16,20,32,64]{
            let now=Instant::now();let route=route();let mut social=SocialState::default();
            let original=(1..n).collect::<BTreeSet<_>>();
            let consenting=original.iter().copied().filter(|id|id%2==0).collect::<BTreeSet<_>>();
            social.observe(route,Some(original.clone()),now);
            if !consenting.is_empty(){assert!(social.reserve(now+QUIET,&consenting).is_some());}
            let joined=now+ROOM_COOLDOWN+QUIET*2;
            let expanded=(1..=n).collect::<BTreeSet<_>>();
            social.observe(route,Some(expanded.clone()),joined);
            assert!(social.reserve(joined+QUIET,&consenting).is_none());
            social.consent_activated(route,n,joined+QUIET*2);
            let accepted=consenting.iter().copied().chain([n]).collect::<BTreeSet<_>>();
            let intro=social.reserve(joined+QUIET*3,&accepted).unwrap();
            assert!(accepted.len()<expanded.len());
            assert_eq!(intro.members,accepted);assert!(!intro.members.contains(&1)); // bystander still refused
            assert!(social.allowed(&intro,&accepted));assert!(social.reserve(joined+QUIET*4,&accepted).is_none());
            eprintln!("SIMULATION newcomer mixed participants={n} refused={} greeting=1 duplicates=0",expanded.len()-accepted.len());
        }
    }
    #[test]
    fn simulated_newcomers_in_large_rooms_are_greeted_once_after_consent(){
        for n in [2u64,4,8,12,16,20,32,64]{
            let now=Instant::now();let route=route();let mut social=SocialState::default();
            let original=(1..n).collect::<BTreeSet<_>>();
            social.observe(route,Some(original.clone()),now);
            let first=social.reserve(now+QUIET,&original).unwrap();
            assert!(social.allowed(&first,&original));
            let joined=now+ROOM_COOLDOWN+QUIET*2;
            let expanded=(1..=n).collect::<BTreeSet<_>>();
            social.observe(route,Some(expanded.clone()),joined);
            assert!(social.reserve(joined+QUIET,&original).is_none());
            social.consent_activated(route,n,joined+QUIET*2);
            let intro=social.reserve(joined+QUIET*3,&expanded).unwrap();
            assert_eq!(intro.kind,GreetingKind::Introduction);
            assert!(social.allowed(&intro,&expanded));
            assert!(social.reserve(joined+QUIET*4,&expanded).is_none());
            eprintln!("SIMULATION newcomer participants={n} pre_consent_greetings=0 after_consent_greetings=1 duplicates=0");
        }
    }
    #[test]
    fn large_roster_cap_fails_closed_then_recovers_verified_group(){
        let now=Instant::now();let route=route();let mut social=SocialState::default();
        let capped=(1..=MAX_VERIFIED_HUMANS as u64).collect::<BTreeSet<_>>();
        let accepted=ids(&[1,64]);
        social.observe(route,Some(capped.clone()),now);
        assert!(social.group_epoch(route,64).is_some());
        assert!(social.quiet_group(route,64,&accepted,now+QUIET).is_some());
        let greeting=social.reserve(now+QUIET,&accepted).unwrap();
        let oversized=(1..=MAX_VERIFIED_HUMANS as u64+1).collect();
        social.observe(route,Some(oversized),now+ROOM_COOLDOWN);
        assert!(social.group_epoch(route,64).is_none());
        assert!(!social.allowed(&greeting,&accepted));
        assert!(social.reserve(now+ROOM_COOLDOWN+QUIET,&accepted).is_none());
        social.observe(route,Some(capped),now+ROOM_COOLDOWN+QUIET*2);
        assert!(social.quiet_group(route,64,&accepted,now+ROOM_COOLDOWN+QUIET*3).is_some());
        assert!(social.reserve(now+ROOM_COOLDOWN+QUIET*3,&accepted).is_none());
    }
    #[test]
    fn delayed_consent_and_transient_unknown_roster_allow_one_safe_opening(){
        let now=Instant::now();let route=route();let mut social=SocialState::default();
        social.observe(route,Some(ids(&[11])),now);
        assert!(social.reserve(now+JOIN_WINDOW+QUIET,&ids(&[])).is_none());
        let approved=now+JOIN_WINDOW+QUIET*2;
        social.consent_activated(route,11,approved);
        social.observe(route,None,approved);
        social.observe(route,Some(ids(&[11])),approved+Duration::from_millis(10));
        assert!(social.reserve(approved+QUIET,&ids(&[])).is_none());
        let ticket=social.reserve(approved+QUIET*2,&ids(&[11])).unwrap();
        assert_eq!(ticket.kind,GreetingKind::Introduction);
        assert!(social.allowed(&ticket,&ids(&[11])));
        social.observe(route,None,approved+QUIET*3);
        social.observe(route,Some(ids(&[11])),approved+QUIET*4);
        social.consent_activated(route,11,approved+PERSON_COOLDOWN);
        assert!(social.reserve(approved+PERSON_COOLDOWN+QUIET,&ids(&[11])).is_none());
    }

    #[test]
    fn completed_conversation_does_not_trigger_late_introduction(){
        let now=Instant::now();let route=route();let mut social=SocialState::default();
        social.observe(route,Some(ids(&[11])),now);
        social.completed_turn(route,11);
        assert!(social.reserve(now+QUIET,&ids(&[11])).is_none());
    }

    #[test]
    fn recognition_is_account_bound_transient_and_newcomer_revokes_ticket(){
        let now=Instant::now();let r=route();let mut social=SocialState::default();
        social.mark_known(11,now);
        social.observe(r,Some(ids(&[11])),now);
        assert!(social.single_member(r,11));
        assert!(!social.single_member(r,12));
        let ticket=social.reserve(now+QUIET,&ids(&[11])).unwrap();
        assert_eq!(ticket.kind,GreetingKind::WelcomeBack);
        social.observe(r,Some(ids(&[11,12])),now+QUIET*2);
        assert!(!social.single_member(r,11));
        assert!(!social.allowed(&ticket,&ids(&[11,12])));
        assert!(social.reserve(now+QUIET*3,&ids(&[11,12])).is_none());
        social.forget(11);social.clear_room();
        social.observe(r,Some(ids(&[11])),now+PERSON_COOLDOWN);
        assert_eq!(social.reserve(now+PERSON_COOLDOWN+QUIET,&ids(&[11])).unwrap().kind,GreetingKind::Introduction);
    }
}
