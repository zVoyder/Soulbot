//! Voice transport for a self-hosted application account. Songbird owns all
//! Discord voice signaling, packet handling, codecs and encryption.

use crate::social::{GreetingTicket,QuietGroup,SocialState,MAX_VERIFIED_HUMANS};
use crate::voice_actions::{SummaryRequest,bounded_summary,PostRequest,PostDestination,VoiceControl};
use crate::voice_consent::{self, Key as ConsentKey};
use crate::memory::{ContactIdentity,ContactMarker,MemoryGateway};
use serenity::all::{
    Cache, Http, ChannelId, ChannelType, CommandDataOptionValue, CommandInteraction,
    Context, CreateCommand, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditInteractionResponse, GuildId, Permissions,
    UserId, VoiceState, ComponentInteraction, CreateActionRow, CreateButton, ButtonStyle, CreateAllowedMentions,
};
use serenity::async_trait;
use discortp::{Packet,rtp::RtpPacket};
use songbird::driver::DecodeMode;
use songbird::{CoreEvent, Event, EventContext, EventHandler, Songbird};
use soulbot_core::discord::{Channel, Destination, DiscordPolicy, Snowflake, VoiceConsent, VoiceRoute};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicBool,AtomicU64, Ordering}};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex};

// A short burst from a full verified room must not starve one speaker
// solely because 64 clients produce packets together. The consumer still
// discards frames older than 500ms; no unbounded transport backlog.
const FRAME_QUEUE: usize = 256;
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// Counters for the verified active voice route, not the text gateway.
/// No channel/account IDs, raw packets, or audio.
#[derive(Clone, Copy, Debug, Default)]
pub struct VoiceDiagnostics {
    pub route_active: bool,
    pub ticks: u64,
    /// Real received speaking packets (not packet-loss concealment entries).
    pub speaking_packets: u64,
    /// Received packets with no verified account mapping, not distinct users.
    pub unknown_speakers: u64,
    pub eligible_packets: u64,
    /// Received eligible packets with decoded PCM, excluding concealment.
    pub decoded_packets: u64,
    pub queued_frames: u64,
    pub dropped_frames: u64,
}
#[derive(Default)]
struct VoiceCounters {
    ticks: AtomicU64, speaking_packets: AtomicU64, unknown_speakers: AtomicU64,
    eligible_packets: AtomicU64, decoded_packets: AtomicU64, queued_frames: AtomicU64, dropped_frames: AtomicU64,
}
impl VoiceCounters {
    fn reset(&self) {
        for counter in [&self.ticks,&self.speaking_packets,&self.unknown_speakers,
            &self.eligible_packets,&self.decoded_packets,&self.queued_frames,&self.dropped_frames] {
            counter.store(0,Ordering::Relaxed);
        }
    }
    fn snapshot(&self) -> VoiceDiagnostics {
        let get=|v:&AtomicU64|v.load(Ordering::Relaxed);
        VoiceDiagnostics { route_active:true,ticks:get(&self.ticks), speaking_packets:get(&self.speaking_packets),
            unknown_speakers:get(&self.unknown_speakers), eligible_packets:get(&self.eligible_packets),
            decoded_packets:get(&self.decoded_packets), queued_frames:get(&self.queued_frames), dropped_frames:get(&self.dropped_frames) }
    }
}

pub struct VoiceConfig {
    pub channels: BTreeSet<Channel>,
}

// Same conservative energy threshold as the turn segmenter. This detects
// a possible audible turn boundary, never meaningful language or barge-in.
fn audible_group_pcm(pcm:&[i16])->bool{
    !pcm.is_empty()&&pcm.iter().map(|&sample|f64::from(sample).powi(2)).sum::<f64>()/pcm.len() as f64>=420.0*420.0
}
/// A bounded queue of attributed decoded frames; the gateway never writes raw
/// audio to disk. Clients must re-check consent before using a queued frame
/// and again before committing a transcript.
pub struct VoiceFrame {
    pub source: Channel,
    pub speaker: Snowflake,
    pub pcm: Vec<i16>,
    pub(crate) captured_at:Instant,
    route: VoiceRoute,
    sessions: Arc<Mutex<Session>>,
    stamp: u64,
    solo_epoch: Option<u64>,
    pub(crate) group_epoch: Option<u64>,
}

/// A finalized-caption storage permit carries no PCM. Revocation and
/// commit are linearized on the same session lock.
pub struct VoiceArchivePermit { sessions:Arc<Mutex<Session>>, route:VoiceRoute, speaker:Snowflake, stamp:u64 }
impl VoiceArchivePermit {
    pub fn commit<T>(self,write:impl FnOnce()->T)->Option<T>{
        let session=self.sessions.lock().ok()?;
        if session.closing||session.route!=Some(self.route)||
            !session.entries.get(&self.speaker).is_some_and(|entry|entry.stamp==self.stamp)||
            !matches!(session.consent(self.route,self.speaker),VoiceConsent::LiveAndArchive|VoiceConsent::All){return None;}
        Some(write())
    }
}
/// Platform display labels, not verified legal identity or instructions.
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct RoomMetadata{
    pub guild_name:Option<String>,
    pub channel_name:Option<String>,
    pub speaker_name:Option<String>,
}

fn display_label(raw:&str)->Option<String>{
    // Preserve normal Unicode names, remove controls and bidirectional/
    // zero-width formatting characters, and bound prompt size. Whitespace
    // becomes single spaces rather than hidden line breaks.
    let clean=raw.chars().map(|ch|if ch.is_whitespace(){' '}else{ch}).filter(|ch|!ch.is_control()&&!matches!(*ch,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')).take(128).collect::<String>();
    let clean=clean.split_whitespace().collect::<Vec<_>>().join(" ");
    (!clean.is_empty()).then_some(clean)
}

impl VoiceFrame {
    pub fn consent_now(&self) -> VoiceConsent {
        self.sessions
            .lock()
            .ok()
            .filter(|session| {
                session
                    .entries
                    .get(&self.speaker)
                    .is_some_and(|entry| entry.stamp == self.stamp)
            })
            .map(|session| session.consent(self.route, self.speaker))
            .unwrap_or_default()
    }

    /// Persistent cross-surface owner memory is strictly more private than
    /// ordinary voice. Exact authenticated account, current solo roster and
    /// archive consent must all hold. A group never receives these records.
    pub fn linked_owner_memory_now(&self)->bool{
        self.sessions.lock().is_ok_and(|mut session|
            session.owner!=0&&session.owner==self.speaker&&session.solo_valid(self)&&
            matches!(session.consent(self.route,self.speaker),VoiceConsent::LiveAndArchive|VoiceConsent::All))
    }
    /// Linearize the bounded memory write with voice consent and room changes.
    pub fn commit_linked_owner_memory<T>(&self,write:impl FnOnce()->T)->Option<T>{
        let mut session=self.sessions.lock().ok()?;
        if session.owner==0||session.owner!=self.speaker||!session.solo_valid(self)||
            !matches!(session.consent(self.route,self.speaker),VoiceConsent::LiveAndArchive|VoiceConsent::All){return None;}
        Some(write())
    }
    pub fn archive_permit(&self)->Option<VoiceArchivePermit>{
        matches!(self.consent_now(),VoiceConsent::All|VoiceConsent::LiveAndArchive).then(||VoiceArchivePermit{
            sessions:Arc::clone(&self.sessions),route:self.route,speaker:self.speaker,stamp:self.stamp})
    }

    /// A nickname is sent only to the owner's local caption surface, and
    /// only for this consenting speaker in the currently connected room.
    pub fn speaker_display_name(&self)->Option<String>{
        if self.consent_now()==VoiceConsent::None{return None;}
        let (cache,_)=self.sessions.lock().ok()?.room_cache.clone()?;
        let guild=cache.guild(GuildId::new(self.source.guild))?;
        let user=UserId::new(self.speaker);
        let voice=guild.voice_states.get(&user)?;
        if voice.channel_id!=Some(ChannelId::new(self.source.channel)){return None;}
        let member=voice.member.as_ref().or_else(||guild.members.get(&user))?;
        let raw=member.nick.as_deref().unwrap_or(&member.user.name);
        let name:String=raw.chars().filter(|c|!c.is_control()).take(64).collect();
        drop(guild);
        (!name.trim().is_empty()&&self.consent_now()!=VoiceConsent::None).then_some(name)
    }

    pub(crate) fn transcription_hints(&self,_character_name:&str)->Vec<String>{
        // ASR must be acoustic-only. Even a single wake name can be copied
        // into the transcript on music, noise or ambiguous speech. Identity
        // and the wake name belong to the downstream turn decision, never
        // the speech recognizer. Actual spoken names remain untouched.
        Vec::new()
    }
    /// Suppress fuzzy wake words that exactly name an opted-in human in
    /// the verified room. Display labels are consulted only locally.
    pub(crate) fn addressed(&self,name:&str,text:&str)->bool{
        if !crate::social::addressed_with_labels(name,text,&[]){return false;}
        let names={
            let Ok(session)=self.sessions.lock()else{return false;};
            if !session.summary_authorized(self){return false;}
            let consent=session.current_consent(self.route,Instant::now());
            let Some((cache,_))=session.room_cache.clone()else{return true;};
            let Some(guild)=cache.guild(GuildId::new(self.source.guild))else{return false;};
            consent.iter().filter(|id|**id!=self.speaker).filter_map(|id|{
                let user=UserId::new(*id);let state=guild.voice_states.get(&user)?;
                if state.channel_id!=Some(ChannelId::new(self.source.channel)){return None;}
                let member=state.member.as_ref().or_else(||guild.members.get(&user))?;
                display_label(member.nick.as_deref().unwrap_or(&member.user.name))
            }).collect::<Vec<_>>()
        };
        crate::social::addressed_with_labels(name,text,&names)
    }
    pub(crate) fn output_muted_now(&self)->bool{self.sessions.lock().is_ok_and(|session|session.summary_authorized(self)&&session.output_muted)}
    pub(crate) fn is_host(&self)->bool{self.sessions.lock().is_ok_and(|session|session.summary_authorized(self)&&session.owner==self.speaker)}
    /// Read only the actively authorized Discord room from the already
    /// available gateway cache. Never infer a server/channel from a
    /// transcript, profile, another participant, or an external request.
    pub(crate) fn room_metadata(&self)->Option<RoomMetadata>{
        let (cache,bot)={
            let session=self.sessions.lock().ok()?;
            if !session.summary_authorized(self){return None;}
            session.room_cache.clone()?
        };
        let details=read_room_metadata(&cache,self.source,bot,Some(self.speaker))?;
        self.sessions.lock().ok().filter(|session|session.summary_authorized(self)).map(|_|details)
    }

    /// Implicit replies require the same verified one-person room throughout
    /// capture, inference and playback. Unknown rosters never qualify.
    pub(crate) fn solo_peer_now(&self) -> bool {
        self.sessions.lock().is_ok_and(|mut session| session.solo_valid(self))
    }

    /// Only the verified application owner in a continuously verified solo
    /// room may opt into the host's configured cloud intelligence. The
    /// ordinary live consent is not third-party cloud authorization.
    pub(crate) fn cloud_owner_now(&self) -> bool {
        self.sessions.lock().is_ok_and(|mut session|
            session.owner != 0 && session.owner == self.speaker && session.solo_valid(self))
    }

    /// Cloud group authorization is stricter than ordinary live consent.
    pub(crate) fn cloud_group_now(&self)->bool {
        self.sessions.lock().is_ok_and(|mut session|{
            let Some(epoch)=session.consented_group(self) else{return false;};
            let now=Instant::now();
            let live=session.current_consent(self.route,now);
            live.iter().all(|id|session.consent(self.route,*id)==VoiceConsent::All)&&
                session.social.consented_group_epoch(self.route,self.speaker,&live)==Some(epoch)
        })
    }

    pub(crate) fn cloud_speaker_now(&self)->bool{
        self.sessions.lock().is_ok_and(|session|session.summary_authorized(self)&&session.consent(self.route,self.speaker)==VoiceConsent::All)
    }
    /// No earlier group exchange may be uploaded after a member departs.
    pub(crate) fn same_cloud_scope(&self,other:&VoiceFrame)->bool{
        self.same_consent_generation(other)&&self.solo_epoch.is_some()&&
            self.solo_epoch==other.solo_epoch&&self.cloud_owner_now()
    }

    pub(crate) fn group_scope_now(&self)->bool{
        let Ok(mut session)=self.sessions.lock()else{return false;};
        if !session.summary_authorized(self){return false;}
        let Some(epoch)=self.group_epoch else{return false;};
        #[cfg(not(test))]
        session.refresh_social(Instant::now());
        #[cfg(test)]
        if session.room_cache.is_some(){session.refresh_social(Instant::now());}
        session.social.group_epoch(self.route,self.speaker)==Some(epoch)
    }

    pub(crate) fn consented_group_now(&self)->Option<u64>{
        self.sessions.lock().ok()?.consented_group(self)
    }

    pub(crate) fn same_group_scope(&self,other:&VoiceFrame)->bool{
        Arc::ptr_eq(&self.sessions,&other.sessions)&&self.route==other.route&&self.group_epoch.is_some()&&
            self.group_epoch==other.group_epoch&&self.consent_now()!=VoiceConsent::None&&other.consent_now()!=VoiceConsent::None
    }

    pub(crate) fn group_ticket_now(&self)->Option<QuietGroup>{
        let mut session=self.sessions.lock().ok()?;
        session.consented_group(self)?;
        let consent=session.current_consent(self.route,Instant::now());
        session.social.group_ticket(self.route,self.speaker,&consent)
    }

    pub(crate) fn quiet_group_now(&self) -> Option<QuietGroup> {
        self.sessions.lock().ok()?.quiet_group(self)
    }

    /// Same speaker, route, consent and persona generation. A fresh opt-in
    /// does not authorize replaying private speech into a new context.
    pub(crate) fn same_consent_generation(&self,other:&VoiceFrame)->bool{
        Arc::ptr_eq(&self.sessions,&other.sessions)&&self.route==other.route&&self.speaker==other.speaker&&self.stamp==other.stamp&&
            self.consent_now()!=VoiceConsent::None&&other.consent_now()!=VoiceConsent::None
    }

    #[cfg(test)]
    pub(crate) fn test_set_output_muted(&self,value:bool){self.sessions.lock().unwrap().output_muted=value;}
    #[cfg(test)]
    pub(crate) fn test_next(&self)->Arc<Self>{
        Arc::new(Self{source:self.source,speaker:self.speaker,pcm:Vec::new(),captured_at:Instant::now(),route:self.route,
            sessions:Arc::clone(&self.sessions),stamp:self.stamp,solo_epoch:self.solo_epoch,group_epoch:self.group_epoch})
    }

    #[cfg(test)]
    pub(crate) fn test_all_consent(&self)->Arc<Self>{
        let mut session=self.sessions.lock().unwrap();
        let people=session.entries.keys().copied().collect::<Vec<_>>();
        let past=Instant::now()-Duration::from_secs(2);
        for id in people{assert!(session.set_consent(self.route,id,VoiceConsent::All));session.entries.get_mut(&id).unwrap().capture_after=past;}
        Arc::new(Self{source:self.source,speaker:self.speaker,pcm:Vec::new(),captured_at:Instant::now(),route:self.route,
            sessions:Arc::clone(&self.sessions),stamp:session.entries.get(&self.speaker).unwrap().stamp,solo_epoch:session.social.solo_epoch(self.route,self.speaker),group_epoch:session.social.group_epoch(self.route,self.speaker)})
    }
    #[cfg(test)]
    pub(crate) fn test_revoke_peer(&self,speaker:Snowflake){let _=self.sessions.lock().unwrap().set_consent(self.route,speaker,VoiceConsent::None);}
    #[cfg(test)]
    pub(crate) fn test_group_peer(&self,speaker:Snowflake)->Arc<Self>{
        let session=self.sessions.lock().unwrap();
        let stamp=session.entries.get(&speaker).unwrap().stamp;
        Arc::new(Self{source:self.source,speaker,pcm:Vec::new(),captured_at:Instant::now(),route:self.route,
            sessions:Arc::clone(&self.sessions),stamp,solo_epoch:None,group_epoch:session.social.group_epoch(self.route,speaker)})
    }

    /// The caller can detect whether adjacent frames belong to a replacement
    /// connection without relying on the channel ID alone.
    pub fn route(&self) -> VoiceRoute {
        self.route
    }
}

struct ConsentEntry {
    stamp: u64,
    allowed: VoiceConsent,
    capture_after: Instant,
}

struct Session {
    // Verified platform application owner, never a transcript or display name.
    owner: Snowflake,
    policy: DiscordPolicy,
    route: Option<VoiceRoute>,
    entries: BTreeMap<Snowflake, ConsentEntry>,
    stamp: u64,
    closing: bool,
    social: SocialState,
    room_cache: Option<(Arc<Cache>,Snowflake)>,
    room_http: Option<Arc<Http>>,
    contact_store:Option<Arc<dyn MemoryGateway>>,
    contact_revisions:BTreeMap<Snowflake,i64>,
    contact_epoch:u64,
    voice_consent_store: Option<PathBuf>,
    persistent_reads_disabled: bool,
    output_muted:bool,
    active_reply: Option<(Snowflake, songbird::tracks::TrackHandle, bool, bool)>,
    active_greeting: Option<(BTreeSet<Snowflake>, songbird::tracks::TrackHandle)>,
    consent_revisions: BTreeMap<Snowflake,u64>,
}

impl Session {
    fn consent(&self, route: VoiceRoute, user: Snowflake) -> VoiceConsent {
        if self.route == Some(route) {
            self.policy.voice_consent(route, user)
        } else {
            VoiceConsent::None
        }
    }

    fn greeting_cloud_scope(&self,ticket:&GreetingTicket)->bool{
        let route=ticket.route;
        let explicitly_cloud=!ticket.members.is_empty()&&ticket.members.iter().all(|speaker|self.consent(route,*speaker)==VoiceConsent::All);
        let owner_solo=self.owner!=0&&ticket.members.len()==1&&ticket.members.contains(&self.owner)&&self.social.single_member(route,self.owner);
        explicitly_cloud||owner_solo
    }
    fn summary_authorized(&self,frame:&VoiceFrame)->bool{
        !self.closing&&self.route==Some(frame.route)&&
            self.entries.get(&frame.speaker).is_some_and(|entry|entry.stamp==frame.stamp)&&
            self.consent(frame.route,frame.speaker)!=VoiceConsent::None
    }

    fn set_consent(&mut self, route: VoiceRoute, user: Snowflake, consent: VoiceConsent) -> bool {
        let Some(stamp) = self.stamp.checked_add(1) else {
            return false;
        };
        if self.policy.set_consent(route, user, consent).is_err() {
            return false;
        }
        self.stamp = stamp;
        self.consent_revisions.insert(user,stamp);
        self.stop_reply(user);
        // Group authorization includes everyone, so a change by any member
        // invalidates tickets and stops already-playing contextual replies.
        if consent!=VoiceConsent::None||self.entries.contains_key(&user){
            self.social.invalidate_scope(route);self.stop_contextual_reply();
        }
        if self.active_greeting.as_ref().is_some_and(|(members,_)| members.contains(&user)) {
            if let Some((_,track)) = self.active_greeting.take() { let _ = track.stop(); }
        }
        self.contact_revisions.remove(&user);
        if consent == VoiceConsent::None {
            self.entries.remove(&user);
        } else {
            self.social.consent_activated(route,user,Instant::now());
            self.entries.insert(
                user,
                ConsentEntry {
                    stamp,
                    allowed: consent,
                    capture_after: Instant::now() + Duration::from_secs(1),
                },
            );
        }
        true
    }

    fn stop_reply(&mut self, account: Snowflake) {
        if self.active_reply.as_ref().is_some_and(|(speaker, _, _, _)| *speaker == account) {
            if let Some((_, track, _, _)) = self.active_reply.take() { let _ = track.stop(); }
        }
    }

    fn solo_valid(&mut self, frame: &VoiceFrame) -> bool {
        let Some(epoch) = frame.solo_epoch else { return false; };
        if self.closing || self.route != Some(frame.route)
            || self.consent(frame.route,frame.speaker) == VoiceConsent::None
            || !self.entries.get(&frame.speaker).is_some_and(|entry| entry.stamp == frame.stamp)
        { return false; }
        #[cfg(not(test))]
        self.refresh_social(Instant::now());
        #[cfg(test)]
        if self.room_cache.is_some() { self.refresh_social(Instant::now()); }
        self.social.solo_epoch(frame.route,frame.speaker) == Some(epoch)
    }

    fn invalidate_room_scope(&mut self, route: VoiceRoute) {
        self.social.invalidate_scope(route);
        if self.active_reply.as_ref().is_some_and(|(_,_,solo,group)| *solo || *group) {
            if let Some((_,track,_,_)) = self.active_reply.take() { let _ = track.stop(); }
        }
    }

    fn stop_contextual_reply(&mut self) {
        if self.active_reply.as_ref().is_some_and(|(_,_,_,group)| *group) {
            if let Some((_,track,_,_)) = self.active_reply.take() { let _ = track.stop(); }
        }
    }

    fn consented_group(&mut self,frame:&VoiceFrame)->Option<u64>{
        let epoch=frame.group_epoch?;
        if !self.summary_authorized(frame){return None;}
        let now=Instant::now();
        #[cfg(not(test))]
        self.refresh_social(now);
        #[cfg(test)]
        if self.room_cache.is_some(){self.refresh_social(now);}
        let consented=self.current_consent(frame.route,now);
        self.social.consented_group_epoch(frame.route,frame.speaker,&consented).filter(|current|*current==epoch)
    }

    fn quiet_group(&mut self, frame: &VoiceFrame) -> Option<QuietGroup> {
        let epoch = frame.group_epoch?;
        if self.closing || self.route != Some(frame.route)
            || self.consent(frame.route,frame.speaker) == VoiceConsent::None
            || !self.entries.get(&frame.speaker).is_some_and(|entry| entry.stamp == frame.stamp)
        { return None; }
        let now = Instant::now();
        #[cfg(not(test))]
        self.refresh_social(now);
        #[cfg(test)]
        if self.room_cache.is_some() { self.refresh_social(now); }
        let consented = self.current_consent(frame.route,now);
        self.social.quiet_group(frame.route,frame.speaker,&consented,now).filter(|ticket| ticket.epoch == epoch)
    }

    fn disconnect(&mut self, route: VoiceRoute) {
        if self.policy.gateway_disconnected(route).is_ok() {
            self.route = None;
            self.output_muted=false;
            self.entries.clear();
            self.consent_revisions.clear();
            if let Some((_, track, _, _)) = self.active_reply.take() { let _ = track.stop(); }
            if let Some((_,track)) = self.active_greeting.take() { let _ = track.stop(); }
            self.contact_revisions.clear();
            self.contact_epoch=self.contact_epoch.saturating_add(1);
            self.room_cache=None;
            self.room_http=None;
            self.social.clear_room();
        }
    }
    fn revoke_contact_cache(&mut self,account:Snowflake){
        self.contact_revisions.remove(&account);
        self.contact_epoch=self.contact_epoch.saturating_add(1);
        self.social.forget(account);
    }
    fn apply_marker(&mut self,account:Snowflake,route:VoiceRoute,stamp:u64,epoch:u64,marker:Option<ContactMarker>){
        if self.contact_epoch!=epoch||self.route!=Some(route)||self.consent(route,account)==VoiceConsent::None||
            !self.entries.get(&account).is_some_and(|entry|entry.stamp==stamp){return;}
        self.contact_revisions.remove(&account);
        if let Some(marker)=marker.filter(|m|m.enabled&&m.revision>0){
            self.contact_revisions.insert(account,marker.revision);
            if marker.known {self.social.mark_known(account,Instant::now());}
        }
    }
    fn refresh_social(&mut self,now:Instant){
        let Some(route)=self.route else {self.social.clear_room();return};
        let people=self.room_cache.as_ref().and_then(|(cache,bot)|room_people(cache,route.channel,*bot));
        self.social.observe(route,people,now);
    }
    fn current_consent(&self,route:VoiceRoute,now:Instant)->BTreeSet<Snowflake>{
        self.entries.iter().filter_map(|(&account,entry)|
            (entry.capture_after<=now&&self.consent(route,account)!=VoiceConsent::None).then_some(account)).collect()
    }

}

#[derive(Clone)]
pub struct VoiceEndpoint {
    sessions: Arc<Mutex<Session>>,
    manager: Arc<Songbird>,
    ctrl: Arc<AsyncMutex<Control>>,
    ready: watch::Receiver<bool>,
    counters: Arc<VoiceCounters>,
}

#[derive(Clone)]
pub(crate) struct GreetingAuthorization {
    pub ticket:GreetingTicket,
    stamps:BTreeMap<Snowflake,u64>,
}
impl GreetingAuthorization {
    pub(crate) fn speaker(&self)->Snowflake{self.ticket.members.iter().next().copied().unwrap_or(0)}
}

/// A timeout after dispatch is deliberately distinguished from a confirmed
/// failure; never retry automatically or claim success without REST response.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum SummaryPost { Posted, Denied, Unconfirmed }

/// An opaque handle for sending audio to the same current route. It rejects
/// turn output when the target session expired or moved.
impl VoiceEndpoint {
    /// Set from the trusted local desktop data folder before starting Discord.
    /// Hosts without a store continue to support call-only explicit consent.
    pub fn set_voice_consent_store(&self, path: PathBuf) {
        if let Ok(mut session) = self.sessions.lock() {
            if session.route.is_none() && !session.closing && session.voice_consent_store.is_none() {
                session.voice_consent_store = Some(path);
            }
        }
    }
    /// Revoke old captured frames, reply audio, and persona familiarity
    /// without clearing the Discord connection or anyone's consent choice.
    pub fn fence_persona_switch(&self) {
        let Ok(mut session)=self.sessions.lock() else{return};
        if let Some((_,track,_,_))=session.active_reply.take(){let _=track.stop();}
        if let Some((_,track))=session.active_greeting.take(){let _=track.stop();}
        session.contact_epoch=session.contact_epoch.saturating_add(1);
        session.contact_revisions.clear();
        session.social=SocialState::default();
        session.stamp=session.stamp.saturating_add(1);
        let stamp=session.stamp;
        for entry in session.entries.values_mut(){entry.stamp=stamp;}
    }
    pub fn diagnostics(&self) -> VoiceDiagnostics {
        let Ok(session) = self.sessions.lock() else { return VoiceDiagnostics::default(); };
        if session.closing || session.route.is_none() { VoiceDiagnostics::default() }
        else { self.counters.snapshot() }
    }
    /// Scheduler can initialize/fence route before the first microphone frame.
    pub(crate) fn current_route(&self)->Option<VoiceRoute>{
        self.sessions.lock().ok().filter(|session|!session.closing).and_then(|session|session.route)
    }
    pub async fn wait_gateway_ready(&self) -> bool {
        let mut ready=self.ready.clone();
        let connected=ready.wait_for(|ready|*ready).await.is_ok(); connected
    }
    /// Revoke all capture and disconnect before ending the official gateway.
    /// The route has been explicitly opened by the host, the join notice
    /// succeeded, and only the verified consenting cohort is considered. No audio analysis
    /// or private facts are needed for a greeting.
    pub(crate) fn reserve_greeting(&self,now:Instant)->Option<GreetingAuthorization>{
        let mut session=self.sessions.lock().ok()?;
        if session.closing||session.output_muted{return None;}
        let route=session.route?;
        session.refresh_social(now);
        let consent=session.current_consent(route,now);
        // Entries may include a user whose voice state just left. Fail closed
        // on any membership mismatch; the voice-state event revokes them.
        let ticket=session.social.reserve(now,&consent)?;
        let stamps=ticket.members.iter().filter_map(|id|session.entries.get(id).map(|entry|(*id,entry.stamp))).collect();
        Some(GreetingAuthorization{ticket,stamps})
    }
    pub(crate) fn greeting_allowed(&self,auth:&GreetingAuthorization,now:Instant)->bool{
        let Ok(mut session)=self.sessions.lock() else{return false};
        if session.closing||session.output_muted||session.route!=Some(auth.ticket.route){return false;}
        session.refresh_social(now);
        let consent=session.current_consent(auth.ticket.route,now);
        auth.stamps.len()==auth.ticket.members.len()&&auth.stamps.iter().all(|(id,stamp)|
            session.entries.get(id).is_some_and(|entry|entry.stamp==*stamp))&&
            session.social.allowed(&auth.ticket,&consent)
    }
    pub(crate) fn greeting_cloud_owner_now(&self,auth:&GreetingAuthorization)->bool {
        if !self.greeting_allowed(auth,Instant::now()){return false;}
        self.sessions.lock().is_ok_and(|session|session.greeting_cloud_scope(&auth.ticket))
    }
    /// Opening greetings know the verified room without identifying specific
    /// listeners. Reservation/consent is checked again after the cache read.
    pub(crate) fn greeting_room_metadata(&self,auth:&GreetingAuthorization)->Option<RoomMetadata>{
        if !self.greeting_allowed(auth,Instant::now()){return None;}
        let (cache,bot)=self.sessions.lock().ok()?.room_cache.clone()?;
        let details=read_room_metadata(&cache,auth.ticket.route.channel,bot,None)?;
        self.greeting_allowed(auth,Instant::now()).then_some(details)
    }

    pub(crate) fn reciprocal_allowed(&self,route:VoiceRoute,account:Snowflake)->bool{
        let Ok(mut session)=self.sessions.lock() else{return false};
        if session.closing||session.route!=Some(route)||session.consent(route,account)==VoiceConsent::None{return false;}
        session.refresh_social(Instant::now());
        session.social.single_member(route,account)
    }
    pub(crate) fn remember_contact(&self,frame:&VoiceFrame){
        let durable={
            let Ok(mut session)=self.sessions.lock() else{return;};
            if session.route!=Some(frame.route)||!session.entries.get(&frame.speaker).is_some_and(|entry|entry.stamp==frame.stamp)
                ||session.consent(frame.route,frame.speaker)==VoiceConsent::None{return;}
            session.social.mark_known(frame.speaker,Instant::now());
            session.social.completed_turn(frame.route,frame.speaker);
            let id=ContactIdentity::new(frame.speaker,frame.source.guild,frame.source.channel);
            session.contact_store.as_ref().cloned().zip(id).zip(session.contact_revisions.get(&frame.speaker).copied())
        };
        // This API can only write the boolean first-contact marker. It is
        // asynchronous, not on the audio or model critical path; the native
        // store checks the exact durable opt-in revision again before writing.
        if let Some(((store,id),revision))=durable{
            tokio::spawn(async move{let _=store.remember_contact(id,revision).await;});
        }
    }
    /// Publish only a directly requested bounded summary of the requesting
    /// participant's authorized conversation, in this very voice channel's
    /// Discord text surface. No model-selected destinations, DMs or mentions.
    pub(crate) async fn post_voice_summary(&self,frame:&VoiceFrame,
        cancelled:&AtomicBool,_request:SummaryRequest,text:&str)->SummaryPost
    {
        self.send_voice_post(frame,cancelled,&PostDestination::Current,text).await
    }

    /// Literal dictated messages need a parsed explicit request. Another
    /// channel is accepted only with owner authentication and exact unique
    /// destination in the current guild, reusing the existing transport policy.
    pub(crate) async fn post_voice_message(&self,frame:&VoiceFrame,
        cancelled:&AtomicBool,request:&PostRequest)->SummaryPost
    {
        self.send_voice_post(frame,cancelled,request.destination(),request.text()).await
    }

    async fn send_voice_post(&self,frame:&VoiceFrame,cancelled:&AtomicBool,
        destination:&PostDestination,text:&str)->SummaryPost
    {
        let Some(text)=bounded_summary(text)else{return SummaryPost::Denied;};
        let route=frame.route();
        if !Arc::ptr_eq(&frame.sessions,&self.sessions)||cancelled.load(Ordering::Acquire){
            return SummaryPost::Denied;
        }
        let ctrl=self.ctrl.lock().await;
        if ctrl.connected!=Some(route)||cancelled.load(Ordering::Acquire){return SummaryPost::Denied;}
        let authorize=|session:&Session|{
            if !session.summary_authorized(frame){return None;}
            let (cache,bot)=session.room_cache.as_ref()?;
            if !can_post_summary(cache,route.channel,*bot,frame.speaker){return None;}
            let target=match destination{
                PostDestination::Current=>route.channel,
                PostDestination::Named(name)=>resolve_named_destination(cache,&session.policy,route.channel,*bot,frame.speaker,name,&text)?,
            };
            let http=Arc::clone(session.room_http.as_ref()?);
            Some((target,http))
        };
        let Some((target,http))=self.sessions.lock().ok().and_then(|session|authorize(&session))else{return SummaryPost::Denied;};
        // Recheck local authorization, exact destination and live permissions
        // immediately before dispatch. Do not retry an uncertain HTTP post.
        if cancelled.load(Ordering::Acquire)||!self.sessions.lock().is_ok_and(|session|authorize(&session).is_some_and(|(current,_)|current==target)){
            return SummaryPost::Denied;
        }
        let message=CreateMessage::new().content(text).allowed_mentions(crate::gateway::allowed_mentions());
        match tokio::time::timeout(Duration::from_secs(8),ChannelId::new(target.channel).send_message(&http,message)).await {
            Ok(Ok(_))=>SummaryPost::Posted,
            _=>SummaryPost::Unconfirmed,
        }
    }

    /// Controls are limited to Soulbot's OWN outgoing audio and connection.
    /// No LLM output or human moderation can reach this path.
    pub(crate) async fn voice_control(&self,frame:&VoiceFrame,cancelled:&AtomicBool,control:VoiceControl)->&'static str{
        if !Arc::ptr_eq(&frame.sessions,&self.sessions)||cancelled.load(Ordering::Acquire){return "voiceControlDenied";}
        let route=frame.route();let guild=GuildId::new(route.channel.guild);
        let mut ctrl=self.ctrl.lock().await;
        if ctrl.connected!=Some(route){return "voiceControlDenied";}
        let authorized=|session:&Session|session.summary_authorized(frame)&&
            (control==VoiceControl::Stop||session.owner==frame.speaker)&&
            session.room_cache.as_ref().is_some_and(|(cache,bot)|account_in_channel(cache,route.channel,frame.speaker)&&account_in_channel(cache,route.channel,*bot));
        if !self.sessions.lock().is_ok_and(|session|authorized(&session)){return "voiceControlDenied";}
        let Some(call)=self.manager.get(guild)else{return "voiceControlDenied";};
        let mut call=call.lock().await;
        if call.current_channel().map(|channel|channel.0.get())!=Some(route.channel.channel){return "voiceControlDenied";}
        {
            let Ok(mut session)=self.sessions.lock()else{return "voiceControlDenied";};
            if cancelled.load(Ordering::Acquire)||!authorized(&session){return "voiceControlDenied";}
            if control!=VoiceControl::Unmute{
                if let Some((_,track,_,_))=session.active_reply.take(){let _=track.stop();}
                if let Some((_,track))=session.active_greeting.take(){let _=track.stop();}
                call.stop();
            }
            if control==VoiceControl::Mute{session.output_muted=true;}
            if control==VoiceControl::Leave{session.disconnect(route);ctrl.follow_guild=None;}
        }
        match control{
            VoiceControl::Stop=>"voiceStopped",
            VoiceControl::Mute=>{
                match tokio::time::timeout(Duration::from_secs(3),call.mute(true)).await{Ok(Ok(()))=>"voiceMuted",_=>"voiceControlUnconfirmed"}
            },
            VoiceControl::Unmute=>{
                if !matches!(tokio::time::timeout(Duration::from_secs(3),call.mute(false)).await,Ok(Ok(()))){return "voiceControlUnconfirmed";}
                let Ok(mut session)=self.sessions.lock()else{return "voiceControlDenied";};
                if !authorized(&session){return "voiceControlDenied";}session.output_muted=false;"voiceUnmuted"
            },
            VoiceControl::Leave=>{
                drop(call);
                if matches!(tokio::time::timeout(Duration::from_secs(5),self.manager.remove(guild)).await,Ok(Ok(()))){ctrl.connected=None;"voiceLeft"}else{"voiceControlUnconfirmed"}
            },
        }
    }

    pub async fn shutdown(&self) {
        if let Ok(mut session) = self.sessions.lock() {
            session.closing = true;
            if let Some(route) = session.route { session.disconnect(route); }
        }
        let mut ctrl = self.ctrl.lock().await;
        ctrl.follow_guild = None;
        let calls: Vec<_> = self.manager.iter().collect();
        for (guild, call) in calls {
            call.lock().await.stop();
            let _ = self.manager.remove(guild).await;
        }
        ctrl.connected = None;
    }
    /// Start a completed audio block only while the exact captured consent
    /// generation is still valid. Re-check under the same session lock used
    /// by revocation, after acquiring the call lock.
    pub(crate) async fn play_authorized(
        &self, frame:&VoiceFrame, cancelled:&std::sync::atomic::AtomicBool, uses_recent:bool,
        solo_only:bool, contextual:Option<QuietGroup>, require_quiet:bool, track:songbird::tracks::Track,
    )->Option<songbird::tracks::TrackHandle>{
        use std::sync::atomic::Ordering;
        if !Arc::ptr_eq(&frame.sessions,&self.sessions){return None;}
        let route=frame.route();
        let call=self.manager.get(GuildId::new(route.channel.guild))?;
        let mut call=call.lock().await;
        let mut session=self.sessions.lock().ok()?;
        if cancelled.load(Ordering::Acquire)||session.closing||session.output_muted||session.route!=Some(route)
            ||!session.entries.get(&frame.speaker).is_some_and(|entry|entry.stamp==frame.stamp)
            ||session.consent(route,frame.speaker)==VoiceConsent::None
            ||call.current_channel().map(|channel|channel.0.get())!=Some(route.channel.channel){return None;}
        if uses_recent{
            session.refresh_social(Instant::now());
            if !session.social.single_member(route,frame.speaker){return None;}
        }
        if solo_only && !session.solo_valid(frame) { return None; }
        if contextual.is_some_and(|ticket|if require_quiet{session.quiet_group(frame)!=Some(ticket)}else{session.consented_group(frame)!=Some(ticket.epoch)}) { return None; }
        let handle = call.play(track);
        session.active_reply = Some((frame.speaker, handle.clone(), solo_only, contextual.is_some()));
        Some(handle)
    }
    pub(crate) async fn play_greeting(&self, auth: &GreetingAuthorization, track: songbird::tracks::Track)
        -> Option<songbird::tracks::TrackHandle>
    {
        let route = auth.ticket.route;
        let call = self.manager.get(GuildId::new(route.channel.guild))?;
        let mut call = call.lock().await;
        let mut session = self.sessions.lock().ok()?;
        if session.closing || session.output_muted || session.route != Some(route)
            || call.current_channel().map(|channel| channel.0.get()) != Some(route.channel.channel)
        { return None; }
        let now = Instant::now();
        session.refresh_social(now);
        let consent = session.current_consent(route,now);
        if auth.stamps.len() != auth.ticket.members.len()
            || !auth.stamps.iter().all(|(id,stamp)| session.entries.get(id).is_some_and(|entry| entry.stamp == *stamp))
            || !session.social.allowed(&auth.ticket,&consent)
        { return None; }
        let handle = call.play(track);
        session.active_greeting = Some((auth.ticket.members.clone(),handle.clone()));
        Some(handle)
    }

    pub async fn play(
        &self,
        route: VoiceRoute,
        input: songbird::input::Input,
    ) -> Option<songbird::tracks::TrackHandle> {
        let call = self.manager.get(GuildId::new(route.channel.guild))?;
        let mut call = call.lock().await;
        let session = self.sessions.lock().ok()?;
        if !session.closing && session.route == Some(route)
            && call.current_channel().map(|channel| channel.0.get()) == Some(route.channel.channel)
        {
            Some(call.play_input(input))
        } else {
            None
        }
    }
}

/// Songbird's raw RTP event (not the older VoiceTick packet) has already
/// transport/DAVE-decrypted the speech and supplies an offset past the
/// COMPLETE RTP extension plus a trailing byte count. Never parse that
/// offset slice as another extension: it starts at the Opus TOC byte.
fn decrypted_opus_payload<'a>(rtp:&'a RtpPacket<'_>,offset:usize,end_pad:usize)->Option<&'a[u8]>{
    let payload=rtp.payload();
    let end=payload.len().checked_sub(end_pad)?;
    if rtp.get_extension()!=0{
        // Validate the original clear RTP extension preamble, not the Opus
        // bytes. A transport-decrypt fallback reports an offset before this
        // complete extension and must not reach the codec.
        let header=payload.get(..4)?;
        let words=u16::from_be_bytes([header[2],header[3]]) as usize;
        if offset!=4+4*words{return None;}
    }else if offset!=0{return None;}
    let opus=payload.get(offset..end)?;
    (!opus.is_empty()).then_some(opus)
}
struct SpeakerDecoder{speaker:Snowflake,stamp:u64,sequence:Option<u16>,last_used:Instant,codec:opus2::Decoder}
fn decode_speaker(decoders:&mut BTreeMap<u32,SpeakerDecoder>,ssrc:u32,speaker:Snowflake,stamp:u64,sequence:u16,opus:&[u8])->Option<Vec<i16>>{
    if decoders.get(&ssrc).is_some_and(|state|state.speaker!=speaker||state.stamp!=stamp){decoders.remove(&ssrc);}
    if !decoders.contains_key(&ssrc){
        if decoders.len()>=MAX_VERIFIED_HUMANS{
            // Oversized/unknown rooms remain speaker-only. Rotate an inactive
            // codec slot so a later consenting speaker is not permanently denied.
            let oldest=decoders.iter().min_by_key(|(_,state)|state.last_used).map(|(&key,_)|key)?;
            decoders.remove(&oldest);
        }
        decoders.insert(ssrc,SpeakerDecoder{speaker,stamp,sequence:None,last_used:Instant::now(),codec:opus2::Decoder::new(48000,opus2::Channels::Stereo).ok()?});
    }
    let decoder=decoders.get_mut(&ssrc)?;
    if decoder.sequence.is_some_and(|last|{let diff=sequence.wrapping_sub(last);diff==0||diff>32768}){return None;}
    let mut pcm=vec![0i16;5760*2];
    let length=decoder.codec.decode(opus,&mut pcm,false).ok()?;
    decoder.sequence=Some(sequence);decoder.last_used=Instant::now();pcm.truncate(length*2);Some(pcm)
}
struct FrameCapture {
    route: VoiceRoute,
    sessions: Arc<Mutex<Session>>,
    cache: Arc<Cache>,
    bot: Snowflake,
    frames: mpsc::Sender<VoiceFrame>,
    speakers: Mutex<BTreeMap<u32, Snowflake>>,
    decoders:Mutex<BTreeMap<u32,SpeakerDecoder>>,
    counters: Arc<VoiceCounters>,
    driver_valid: AtomicBool,
}

fn account_in_channel(cache: &Cache, channel: Channel, account: Snowflake) -> bool {
    if account == 0 {
        return false;
    }
    cache.guild(GuildId::new(channel.guild)).and_then(|guild| {
        guild
            .voice_states
            .get(&UserId::new(account))
            .and_then(|state| state.channel_id)
    }) == Some(ChannelId::new(channel.channel))
}

fn can_participate(cache: &Cache, route: Channel, bot: Snowflake) -> bool {
    if bot == 0 {
        return false;
    }
    let Some(guild) = cache.guild(GuildId::new(route.guild)) else {
        return false;
    };
    let Some(voice) = guild.channels.get(&ChannelId::new(route.channel)) else {
        return false;
    };
    if voice.kind != ChannelType::Voice {
        return false;
    }
    let Some(member) = guild.members.get(&UserId::new(bot)) else {
        return false;
    };
    guild.user_permissions_in(voice, member).contains(
        Permissions::VIEW_CHANNEL
            | Permissions::CONNECT
            | Permissions::SPEAK
            | Permissions::SEND_MESSAGES,
    )
}

fn read_room_metadata(cache:&Cache,route:Channel,bot:Snowflake,speaker:Option<Snowflake>)->Option<RoomMetadata>{
    if !can_participate(cache,route,bot)||!account_in_channel(cache,route,bot){return None;}
    if speaker.is_some_and(|id|id==bot||!account_in_channel(cache,route,id)){return None;}
    let guild=cache.guild(GuildId::new(route.guild))?;
    let channel=guild.channels.get(&ChannelId::new(route.channel))?;
    if channel.kind!=ChannelType::Voice{return None;}
    let speaker_name=speaker.and_then(|id|{
        let user=UserId::new(id);
        let voice=guild.voice_states.get(&user)?;
        let member=voice.member.as_ref().or_else(||guild.members.get(&user))?;
        if member.user.bot{return None;}
        display_label(member.nick.as_deref().unwrap_or(&member.user.name))
    });
    Some(RoomMetadata{guild_name:display_label(&guild.name),channel_name:display_label(&channel.name),speaker_name})
}

fn can_post_summary(cache:&Cache,route:Channel,bot:Snowflake,requester:Snowflake)->bool{
    if requester==bot||requester==0||!account_in_channel(cache,route,bot)||!account_in_channel(cache,route,requester){
        return false;
    }
    let Some(guild)=cache.guild(GuildId::new(route.guild))else{return false;};
    let Some(channel)=guild.channels.get(&ChannelId::new(route.channel))else{return false;};
    if channel.kind!=ChannelType::Voice{return false;}
    let needed=Permissions::VIEW_CHANNEL|Permissions::SEND_MESSAGES;
    [bot,requester].into_iter().all(|account|{
        let id=UserId::new(account);
        guild.members.get(&id).or_else(||guild.voice_states.get(&id).and_then(|state|state.member.as_ref())).is_some_and(|member|
            (account==bot||!member.user.bot)&&guild.user_permissions_in(channel,member).contains(needed))
    })
}

fn resolve_named_destination(cache:&Cache,policy:&DiscordPolicy,source:Channel,bot:Snowflake,requester:Snowflake,name:&str,text:&str)->Option<Channel>{
    let guild=cache.guild(GuildId::new(source.guild))?;
    let member=|account:Snowflake|{
        let id=UserId::new(account);
        guild.members.get(&id).or_else(||guild.voice_states.get(&id).and_then(|state|state.member.as_ref()))
    };
    let owner=member(requester)?;
    if owner.user.bot{return None;}
    let bot_member=member(bot)?;
    let needed=Permissions::VIEW_CHANNEL|Permissions::SEND_MESSAGES;
    let available=guild.channels.values().filter(|channel|channel.kind==ChannelType::Text).map(|channel|Destination{
        channel:Channel{guild:source.guild,channel:channel.id.get()},
        name:&channel.name,
        owner_can_view_and_send:guild.user_permissions_in(channel,owner).contains(needed),
        bot_can_view_and_send:guild.user_permissions_in(channel,bot_member).contains(needed),
    }).collect::<Vec<_>>();
    policy.owner_send(source,requester,name,text,&available).ok().map(|action|action.destination)
}

fn consenting_room_members(cache: &Cache, route: Channel, bot: Snowflake) -> Vec<Snowflake> {
    let Some(guild) = cache.guild(GuildId::new(route.guild)) else { return Vec::new(); };
    guild.voice_states.iter().filter_map(|(id,state)| {
        (id.get() != bot && state.channel_id == Some(ChannelId::new(route.channel))
            && state.member.as_ref().or_else(|| guild.members.get(id)).is_some_and(|member| !member.user.bot))
            .then_some(id.get())
    }).collect()
}

/// Trust only Discord's current authoritative voice membership. A missing
/// member record or another bot makes spontaneous output ambiguous; silence.
fn room_people(cache:&Cache,route:Channel,bot:Snowflake)->Option<BTreeSet<Snowflake>>{
    if !can_participate(cache,route,bot)||!account_in_channel(cache,route,bot){return None;}
    let guild=cache.guild(GuildId::new(route.guild))?;
    let mut people=BTreeSet::new();
    for (id,state) in &guild.voice_states{
        if state.channel_id!=Some(ChannelId::new(route.channel))||id.get()==bot{continue;}
        let member=state.member.as_ref().or_else(||guild.members.get(id))?;
        if member.user.bot{return None;}
        people.insert(id.get());
        if people.len()>MAX_VERIFIED_HUMANS{return None;}
    }
    (!people.is_empty()).then_some(people)
}

#[async_trait]
impl EventHandler for FrameCapture {
    async fn act(&self, event: &EventContext<'_>) -> Option<Event> {
        match event {
            EventContext::SpeakingStateUpdate(speaking) => {
                if let Ok(mut speakers) = self.speakers.lock() {
                    if let Some(user) = speaking.user_id {
                        speakers.insert(speaking.ssrc, user.0);
                    } else {
                        speakers.remove(&speaking.ssrc);
                    }
                }
            }
            EventContext::ClientDisconnect(disconnected) => {
                let user = disconnected.user_id.0;
                if let Ok(mut speakers) = self.speakers.lock() {
                    speakers.retain(|_, candidate| *candidate != user);
                }
                if let Ok(mut session) = self.sessions.lock() {
                    if session.route == Some(self.route) {
                        if session.entries.contains_key(&user){session.invalidate_room_scope(self.route);}
                        session.set_consent(self.route, user, VoiceConsent::None);
                    }
                }
            }
            EventContext::RtpPacket(packet) => {
                if !self.driver_valid.load(Ordering::Acquire)||!account_in_channel(&self.cache,self.route.channel,self.bot)||
                    !can_participate(&self.cache,self.route.channel,self.bot){return None;}
                let rtp=packet.rtp();let ssrc=rtp.get_ssrc();
                self.counters.ticks.fetch_add(1,Ordering::Relaxed);
                self.counters.speaking_packets.fetch_add(1,Ordering::Relaxed);
                let speaker=self.speakers.lock().ok().and_then(|speakers|speakers.get(&ssrc).copied());
                let Some(speaker)=speaker.filter(|id|*id!=self.bot)else{self.counters.unknown_speakers.fetch_add(1,Ordering::Relaxed);return None;};
                let Ok(mut session)=self.sessions.lock()else{return None;};
                if session.closing||session.route!=Some(self.route){return None;}
                let Ok(mut decoders)=self.decoders.lock()else{return None;};
                // Discard all codec state from revoked generations before decoding.
                decoders.retain(|_,decoder|session.entries.get(&decoder.speaker).is_some_and(|entry|entry.stamp==decoder.stamp));
                let Some(entry)=session.entries.get(&speaker)else{return None;};
                if entry.allowed==VoiceConsent::None||entry.capture_after>Instant::now()||!account_in_channel(&self.cache,self.route.channel,speaker){return None;}
                let stamp=entry.stamp;self.counters.eligible_packets.fetch_add(1,Ordering::Relaxed);
                let Some(opus)=decrypted_opus_payload(&rtp,packet.payload_offset,packet.payload_end_pad)else{return None;};
                let seq:u16=rtp.get_sequence().into();
                let Some(pcm)=decode_speaker(&mut decoders,ssrc,speaker,stamp,seq,opus)else{return None;};
                self.counters.decoded_packets.fetch_add(1,Ordering::Relaxed);
                if audible_group_pcm(&pcm){session.social.activity(self.route,Instant::now());}
                session.refresh_social(Instant::now());
                let sent=self.frames.try_send(VoiceFrame{source:self.route.channel,speaker,pcm,captured_at:Instant::now(),route:self.route,
                    sessions:Arc::clone(&self.sessions),stamp,solo_epoch:session.social.solo_epoch(self.route,speaker),
                    group_epoch:session.social.group_epoch(self.route,speaker)}).is_ok();
                if sent{self.counters.queued_frames.fetch_add(1,Ordering::Relaxed);}else{self.counters.dropped_frames.fetch_add(1,Ordering::Relaxed);}
            }
            EventContext::DriverDisconnect(_) | EventContext::DriverReconnect(_) => {
                self.driver_valid.store(false,Ordering::Release);
                if let Ok(mut session) = self.sessions.lock() {
                    session.disconnect(self.route);
                }
            }
            _ => {}
        }
        None
    }
}

#[derive(Default)]
struct Control {
    follow_guild: Option<Snowflake>,
    // Retain the last transport guild until Discord acknowledges a leave,
    // even if its recording policy has already been revoked.
    connected: Option<VoiceRoute>,
}

const CONSENT_PROMPT_PREFIX:&str="soulbot-consent:";
const PRIVACY_PANEL_PREFIX:&str="soulbot-privacy:";
const CONSENT_DISCLOSURE:&str="Accept allows your voice transcription, local transcript archive, private account memory, Discord display name and familiarity. Private account memory may be recalled across enabled servers; cross-surface memory is available only to the explicitly linked owner in private desktop or consented solo voice, never group replies. In this server, if the host enables cloud, directed text, transcript text and consented context may go to the configured cloud model (not raw audio). You can turn consent off any time. Turning it off stops future processing and private memory use. Use /memory clear to erase your retained memory and archive in this server.";
#[derive(Clone,Copy,Debug)]
struct PrivacyPanel{guild:GuildId,channel:ChannelId,actor:Snowflake,bot:Snowflake,nonce:u64,route:Option<VoiceRoute>,revision:u64,on:bool,clear_only:bool,created:Instant}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
struct ConsentPrompt{route:VoiceRoute,bot:Snowflake,actor:Snowflake,revision:u64,nonce:u64}
impl ConsentPrompt{
    fn current(self,route:Option<VoiceRoute>,revision:u64,closing:bool)->bool{
        !closing&&route==Some(self.route)&&revision==self.revision
    }
}

#[derive(Default)]
struct PromptBook{sent:BTreeMap<(Snowflake,Snowflake),ConsentPrompt>,suppressed:BTreeSet<(Snowflake,Snowflake)>,panels:BTreeMap<(Snowflake,Snowflake),PrivacyPanel>}
impl PromptBook{
    fn reserve(&mut self,route:VoiceRoute,bot:Snowflake,actor:Snowflake,revision:u64,nonce:u64)->Option<ConsentPrompt>{
        let key=(route.channel.guild,actor);
        if self.suppressed.contains(&key)||self.sent.get(&key).is_some_and(|p|p.route==route)||self.sent.len()>=1024{return None;}
        let prompt=ConsentPrompt{route,bot,actor,revision,nonce};self.sent.insert(key,prompt);Some(prompt)
    }
    fn suppress(&mut self,guild:Snowflake,actor:Snowflake){self.sent.remove(&(guild,actor));self.suppressed.insert((guild,actor));}
    fn find(&self,actor:Snowflake,nonce:u64)->Option<ConsentPrompt>{self.sent.values().copied().find(|p|p.actor==actor&&p.nonce==nonce)}
}
pub(crate) struct VoiceRuntime {
    owner: Snowflake,
    channels: BTreeSet<Channel>,
    discovered: bool,
    contact_ops:AsyncMutex<()>,
    prompts:Mutex<PromptBook>,
    ctrl: Arc<AsyncMutex<Control>>,
    sessions: Arc<Mutex<Session>>,
    manager: Arc<Songbird>,
    frames: mpsc::Sender<VoiceFrame>,
    ready: watch::Sender<bool>,
    counters: Arc<VoiceCounters>,
}

impl VoiceRuntime {
    pub(crate) fn new(
        owner: Snowflake,
        guilds: &BTreeSet<Snowflake>,
        config: VoiceConfig,
    ) -> (Self, VoiceEndpoint, mpsc::Receiver<VoiceFrame>) {
        Self::new_scoped(owner, guilds, config, false)
    }

    pub(crate) fn discovered(owner: Snowflake) -> (Self, VoiceEndpoint, mpsc::Receiver<VoiceFrame>) {
        Self::new_scoped(owner, &BTreeSet::new(), VoiceConfig { channels: BTreeSet::new() }, true)
    }

    fn new_scoped(
        owner: Snowflake, guilds: &BTreeSet<Snowflake>, config: VoiceConfig, discovered: bool,
    ) -> (Self, VoiceEndpoint, mpsc::Receiver<VoiceFrame>) {
        let (frames, receive) = mpsc::channel(FRAME_QUEUE);
        let manager = Songbird::serenity_from_config(
            songbird::Config::default().decode_mode(DecodeMode::Decrypt),
        );
        let sessions = Arc::new(Mutex::new(Session {
            owner,
            policy: DiscordPolicy::new(
                0,
                owner,
                guilds.iter().copied(),
                config.channels.iter().copied(),
            ),
            route: None,
            entries: BTreeMap::new(),
            stamp: 0,
            closing: false,
            social:SocialState::default(),
            room_cache:None,room_http:None,
            contact_store:None,
            contact_revisions:BTreeMap::new(),
            contact_epoch:0,
            voice_consent_store:None,
            persistent_reads_disabled:false,
            output_muted:false,active_reply:None,
            active_greeting:None,
            consent_revisions:BTreeMap::new(),
        }));
        let ctrl = Arc::new(AsyncMutex::new(Control::default()));
        let (ready, ready_rx) = watch::channel(false);
        let counters = Arc::new(VoiceCounters::default());
        let endpoint = VoiceEndpoint {
            manager: Arc::clone(&manager),
            sessions: Arc::clone(&sessions),
            ctrl: Arc::clone(&ctrl),
            ready: ready_rx,
            counters: Arc::clone(&counters),
        };
        (
            Self {
                owner,
                channels: config.channels,
                discovered,
                contact_ops:AsyncMutex::new(()),
                prompts:Mutex::new(PromptBook::default()),
                sessions,
                frames,
                manager,
                ctrl,
                ready,
                counters,
            },
            endpoint,
            receive,
        )
    }

    pub(crate) fn mark_gateway_ready(&self) { self.ready.send_replace(true); }
    pub(crate) fn set_contact_store(&self,store:Option<Arc<dyn MemoryGateway>>){
        if let Ok(mut session)=self.sessions.lock(){session.contact_store=store;}
    }
    async fn load_familiarity(&self,account:Snowflake){
        let prepared={
            let Ok(session)=self.sessions.lock() else{return};
            let Some(route)=session.route else{return};
            let Some(stamp)=session.entries.get(&account).map(|e|e.stamp) else{return};
            let Some(store)=session.contact_store.clone() else{return};
            let Some(identity)=ContactIdentity::new(account,route.channel.guild,route.channel.channel) else{return};
            (route,stamp,session.contact_epoch,store,identity)
        };
        let (route,stamp,epoch,store,identity)=prepared;
        let marker=store.contact_marker(identity).await;
        if let Ok(mut session)=self.sessions.lock(){session.apply_marker(account,route,stamp,epoch,marker);}
    }
    /// Only known membership of the active voice room qualifies for a
    /// one targeted room prompt. Failed delivery is not retried during this route.
    fn prompt_consent(&self,ctx:&Context,route:VoiceRoute,bot:Snowflake,account:Snowflake){
        if !account_in_channel(&ctx.cache,route.channel,account)||!account_in_channel(&ctx.cache,route.channel,bot){return;}
        let prompt={
            let Ok(session)=self.sessions.lock()else{return;};
            if session.closing||session.route!=Some(route)||session.consent(route,account)!=VoiceConsent::None||session.persistent_reads_disabled{return;}
            let key=match ConsentKey::new(bot,route.channel.guild,account){Some(key)=>key,None=>return};
            if let Some(path)=session.voice_consent_store.as_ref(){
                match voice_consent::load(path,key){Ok(None)=>{},_=>return}
            }
            static NEXT:AtomicU64=AtomicU64::new(1);
            let nonce=(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64)^NEXT.fetch_add(1,Ordering::Relaxed);
            let Ok(mut book)=self.prompts.lock()else{return;};
            let Some(prompt)=book.reserve(route,bot,account,session.consent_revisions.get(&account).copied().unwrap_or(0),nonce)else{return;};prompt
        };
        let ctx=ctx.clone();let sessions=Arc::clone(&self.sessions);
        tokio::spawn(async move{
            if !sessions.lock().is_ok_and(|s|!s.closing&&s.route==Some(prompt.route)&&s.consent(prompt.route,prompt.actor)==VoiceConsent::None){return;}
            if !account_in_channel(&ctx.cache,prompt.route.channel,prompt.actor){return;}
            let controls=CreateActionRow::Buttons(vec![
                CreateButton::new(format!("{CONSENT_PROMPT_PREFIX}{}:accept",prompt.nonce)).label("Accept / Accetta").style(ButtonStyle::Success),
                CreateButton::new(format!("{CONSENT_PROMPT_PREFIX}{}:decline",prompt.nonce)).label("Decline / Rifiuta").style(ButtonStyle::Secondary)]);
            let message=CreateMessage::new().content(format!("<@{}> Soulbot is in your current voice channel. {} Decline stops processing in this server and disables use of your private account memory. Manage permissions with /consent or erase your data with /memory clear.\n\nSoulbot è nel tuo canale vocale. Accettando autorizzi trascrizione, archivio locale, memoria privata del tuo account, nome Discord e riconoscimento; se attivo, testo e contesto autorizzato possono essere inviati al modello Cloud (non l’audio) in questo server. Usa /consent per revocare e /memory clear per cancellare i tuoi dati.",prompt.actor,CONSENT_DISCLOSURE))
                .allowed_mentions(CreateAllowedMentions::new().users([UserId::new(prompt.actor)]))
                .components(vec![controls]);
            // No alternate channel or broader mention if this fails.
            let _=tokio::time::timeout(Duration::from_secs(8),ChannelId::new(prompt.route.channel.channel).send_message(&ctx.http,message)).await;
        });
    }

    fn privacy_on(&self,guild:GuildId,bot:Snowflake,actor:Snowflake)->bool{
        let Some(key)=ConsentKey::new(bot,guild.get(),actor)else{return false};
        self.sessions.lock().is_ok_and(|session|{
            session.route.is_some_and(|route|route.channel.guild==guild.get()&&session.consent(route,actor)!=VoiceConsent::None)||
            session.voice_consent_store.as_ref().is_some_and(|path|voice_consent::load(path,key).ok().flatten().is_some())
        })
    }

    async fn private_memory_consent(&self,guild:GuildId,channel:ChannelId,actor:Snowflake,enabled:bool,observed:Option<String>)->bool{
        let Some(identity)=ContactIdentity::new(actor,guild.get(),channel.get())else{return false};
        let store=self.sessions.lock().ok().and_then(|session|session.contact_store.clone());
        let Some(store)=store else{return !enabled};
        store.conversation_consent(identity,enabled,observed).await
    }

    async fn disable_combined(&self,guild:GuildId,channel:ChannelId,bot:Snowflake,actor:Snowflake)->String{
        let status=self.revoke_voice(guild,bot,actor);
        let store=self.sessions.lock().ok().and_then(|s|s.contact_store.clone());
        let private=self.private_memory_consent(guild,channel,actor,false,None).await;
        let linked=match &store{Some(s)=>s.revoke_linked_voice_memory(guild.get(),actor).await,None=>true};
        if private&&linked{format!("{status} Private memory and names are no longer in use. Use /memory clear to erase retained data.")}
        else{format!("{status} Complete memory revocation could not be verified. Open /consent again and retry.")}
    }

    async fn enable_combined(&self,ctx:&Context,guild:GuildId,channel:ChannelId,bot:Snowflake,actor:Snowflake,requested:(VoiceRoute,u64),observed:Option<String>)->String{
        let status=self.consent(ctx,guild,bot,actor,Some(VoiceConsent::All),Some(requested));
        if !self.sessions.lock().is_ok_and(|s|s.consent(requested.0,actor)==VoiceConsent::All){return status.into();}
        if !self.private_memory_consent(guild,channel,actor,true,observed).await{
            self.revoke_voice(guild,bot,actor);
            return "Consent is off: the combined private memory/name permission could not be saved. Try /consent again.".into()
        }
        if let Ok(mut book)=self.prompts.lock(){book.suppress(guild.get(),actor);}
        self.load_familiarity(actor).await;
        "Consent enabled: transcription, local archive, private account memory, Discord display name, familiarity and any configured cloud text in this server. Use /consent to turn it off; use /memory clear to erase your data.".into()
    }

    async fn privacy_panel(&self,ctx:&Context,command:CommandInteraction,bot:Snowflake,clear_only:bool){
        let Some(guild)=command.guild_id else{return};
        let actor=command.user.id.get();
        let on=self.privacy_on(guild,bot,actor);
        let (route,revision)=match self.sessions.lock(){Ok(s)=>(s.route.filter(|r|r.channel.guild==guild.get()),s.consent_revisions.get(&actor).copied().unwrap_or(0)),Err(_)=>return};
        static NEXT:AtomicU64=AtomicU64::new(1);
        let nonce=(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64)^NEXT.fetch_add(1,Ordering::Relaxed);
        let panel=PrivacyPanel{guild,channel:command.channel_id,actor,bot,nonce,route,revision,on,clear_only,created:Instant::now()};
        if let Ok(mut book)=self.prompts.lock(){
            book.panels.retain(|_,p|p.created.elapsed()<Duration::from_secs(300));
            if book.panels.len()>=1024{return;}
            book.panels.insert((guild.get(),actor),panel);
        }else{return;}
        let primary=if clear_only{CreateButton::new(format!("{PRIVACY_PANEL_PREFIX}{nonce}:clear")).label("Clear my memory / Cancella memoria").style(ButtonStyle::Danger)}else if on{CreateButton::new(format!("{PRIVACY_PANEL_PREFIX}{nonce}:off")).label("Disable / Disattiva").style(ButtonStyle::Danger)}
            else{CreateButton::new(format!("{PRIVACY_PANEL_PREFIX}{nonce}:accept")).label("Accept / Accetta").style(ButtonStyle::Success)};
        let content=if clear_only{"Erase your own private companion memory across Discord servers, saved names, familiarity and any linked Discord-origin memory extracts? This also removes your raw voice archive in the current server. Your permission, other users’ memories and desktop-origin memory are unchanged.".into()}else if on{format!("Consent is ON. Disabling turns off future processing and private memory use. Use /memory clear to erase retained notes and your archive.\n\n{CONSENT_DISCLOSURE}")}
            else{format!("Consent is OFF. {CONSENT_DISCLOSURE}")};
        let _=command.create_response(&ctx.http,CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new().ephemeral(true).content(content)
                .components(vec![CreateActionRow::Buttons(vec![primary])]).allowed_mentions(CreateAllowedMentions::new()))).await;
    }

    async fn privacy_component(&self,ctx:&Context,component:&ComponentInteraction,bot:Snowflake,value:&str){
        let Some((id,choice))=value.split_once(':')else{return};
        let Ok(nonce)=id.parse::<u64>()else{return};
        let Some(guild)=component.guild_id else{return};
        let actor=component.user.id.get();
        let _guard=self.contact_ops.lock().await;
        let panel=self.prompts.lock().ok().and_then(|mut book|{
            let p=book.panels.get(&(guild.get(),actor)).copied()?;
            if p.actor!=actor||p.bot!=bot||p.nonce!=nonce||p.guild!=guild||p.channel!=component.channel_id||p.created.elapsed()>=Duration::from_secs(300){return None}
            book.panels.remove(&(guild.get(),actor));Some(p)
        });
        let result=if let Some(panel)=panel{
            match choice{
                "off" if panel.on&&!panel.clear_only=>self.disable_combined(guild,component.channel_id,bot,actor).await,
                "clear" if panel.clear_only=>{
                    // Fence in-flight captions/results while clearing, without changing
                    // the persistent permission. New turns may begin afterwards.
                    let suspended=self.sessions.lock().ok().and_then(|mut session|{
                        session.revoke_contact_cache(actor);
                        let route=session.route.filter(|r|r.channel.guild==guild.get())?;
                        let grant=session.consent(route,actor);
                        if grant==VoiceConsent::None{return None}
                        session.set_consent(route,actor,VoiceConsent::None).then_some((route,grant))
                    });
                    let store=self.sessions.lock().ok().and_then(|s|s.contact_store.clone());
                    let result=match (store,ContactIdentity::new(actor,guild.get(),component.channel_id.get())){
                        (Some(s),Some(id))=>{let notes=s.clear_personal_memory(id).await;let archive=s.clear_voice_archive(guild.get(),actor).await;notes&&archive},_=>false
                    };
                    if let Some((route,grant))=suspended{
                        if let Ok(mut session)=self.sessions.lock(){
                            if session.route==Some(route)&&!session.closing{session.set_consent(route,actor,grant);}
                        }
                    }
                    if result{"Your Discord companion memory, names and voice archive in this server were cleared. Consent is unchanged.".into()}else{"Memory clearing could not be verified.".into()}
                }
                "accept" if !panel.on&&!panel.clear_only&&!self.privacy_on(guild,bot,actor)=>{
                    let name=component.member.as_ref().and_then(|m|m.nick.as_deref()).and_then(crate::memory::observed_name)
                        .or_else(||component.user.global_name.as_deref().and_then(crate::memory::observed_name))
                        .or_else(||crate::memory::observed_name(&component.user.name));
                    match panel.route{Some(route)=>self.enable_combined(ctx,guild,component.channel_id,bot,actor,(route,panel.revision),name).await,
                        None=>"Join Soulbot's voice room, then use /consent again.".into()}
                }
                _=>"Consent changed. Open /consent again.".into(),
            }
        }else{"Consent request expired. Open /consent again.".into()};
        let _=component.create_response(&ctx.http,CreateInteractionResponse::Message(CreateInteractionResponseMessage::new().ephemeral(true).content(result).allowed_mentions(CreateAllowedMentions::new()))).await;
    }

    pub(crate) async fn consent_component(&self,ctx:&Context,component:ComponentInteraction,bot:Snowflake){
        if component.user.bot{return;}
        if let Some(value)=component.data.custom_id.strip_prefix(PRIVACY_PANEL_PREFIX){
            self.privacy_component(ctx,&component,bot,value).await;return;
        }
        let Some(value)=component.data.custom_id.strip_prefix(CONSENT_PROMPT_PREFIX)else{return;};
        let Some((id,choice))=value.split_once(':')else{return;};
        let Ok(nonce)=id.parse::<u64>()else{return;};
        if !matches!(choice,"accept"|"decline"){return;}
        let actor=component.user.id.get();
        let prompt=self.prompts.lock().ok().and_then(|book|book.find(actor,nonce));
        let _contact=self.contact_ops.lock().await;
        let status=if let Some(prompt)=prompt.filter(|p|p.bot==bot&&component.guild_id==Some(GuildId::new(p.route.channel.guild))&&component.channel_id==ChannelId::new(p.route.channel.channel)&&account_in_channel(&ctx.cache,p.route.channel,actor)&&account_in_channel(&ctx.cache,p.route.channel,bot)){
            let current=self.sessions.lock().is_ok_and(|s|prompt.current(s.route,s.consent_revisions.get(&actor).copied().unwrap_or(0),s.closing));
            if current {
                let guild=GuildId::new(prompt.route.channel.guild);
                if choice=="decline"{self.disable_combined(guild,component.channel_id,bot,actor).await}
                else{
                    let name=component.member.as_ref().and_then(|m|m.nick.as_deref()).and_then(crate::memory::observed_name)
                        .or_else(||component.user.global_name.as_deref().and_then(crate::memory::observed_name))
                        .or_else(||crate::memory::observed_name(&component.user.name));
                    self.enable_combined(ctx,guild,component.channel_id,bot,actor,(prompt.route,prompt.revision),name).await
                }
            }else{"Consent request expired. Use /consent in the current server.".into()}
        }else{"Consent request expired. Use /consent in the current server.".into()};
        let _=component.create_response(&ctx.http,CreateInteractionResponse::Message(
            CreateInteractionResponseMessage::new().ephemeral(true).content(status).allowed_mentions(CreateAllowedMentions::new()))).await;
    }

    pub(crate) fn text_cloud_permission(&self,guild:Snowflake,actor:Snowflake,bot:Snowflake)->Arc<dyn Fn()->bool+Send+Sync>{
        let sessions=Arc::clone(&self.sessions);
        Arc::new(move||{
            let Some(key)=ConsentKey::new(bot,guild,actor)else{return false;};
            let Ok(session)=sessions.lock()else{return false;};
            if session.closing||session.persistent_reads_disabled{return false;}
            if session.route.is_some_and(|route|route.channel.guild==guild&&session.consent(route,actor)==VoiceConsent::All){return true;}
            session.voice_consent_store.as_ref().is_some_and(|path|voice_consent::load(path,key).ok().flatten().is_some_and(|grant|grant.scope==VoiceConsent::All))
        })
    }

    pub(crate) fn manager(&self) -> Arc<Songbird> {
        Arc::clone(&self.manager)
    }

    pub(crate) fn commands() -> Vec<CreateCommand> {
        vec![
            CreateCommand::new("join").description("Join the host's available voice channel"),
            CreateCommand::new("leave").description("Stop voice and stop following the host"),
            CreateCommand::new("follow")
                .description("Follow the host across permitted channels in this server"),
            CreateCommand::new("consent").description("Enable or disable your speech, memory and name permissions"),
        ]
    }

    pub(crate) fn matches(name: &str) -> bool {
        matches!(name, "join" | "leave" | "follow" | "consent" | "memory")
    }

    pub(crate) async fn dispatch(
        &self,
        ctx: &Context,
        command: CommandInteraction,
        bot_id: Snowflake,
    ) {
        let Some(guild) = command.guild_id else {
            return;
        };
        if command.user.bot{return;}
        let requester = command.user.id.get();
        let name = command.data.name.as_str();
        if name=="consent"{
            self.privacy_panel(ctx,command,bot_id,false).await;return;
        }
        if name=="memory"{
            if matches!(command.data.options.as_slice(),[option] if option.name=="clear"&&matches!(&option.value,CommandDataOptionValue::SubCommand(values) if values.is_empty())){
                self.privacy_panel(ctx,command,bot_id,true).await;
            }else{
                let _=command.create_response(&ctx.http,CreateInteractionResponse::Message(
                    CreateInteractionResponseMessage::new().ephemeral(true).content("Only /memory clear is available. Use /consent to manage permissions."))).await;
            }
            return;
        }
        if command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Defer(
                    CreateInteractionResponseMessage::new().ephemeral(true),
                ),
            )
            .await
            .is_err()
        {
            return;
        }
        let status = if requester != self.owner || bot_id == 0 {
            "Only the Soulbot host can manage its voice connection."
        } else {
            let mut ctrl = self.ctrl.lock().await;
            match name {
                "leave" => {
                    ctrl.follow_guild = None;
                    if self.leave(&mut ctrl).await {
                        "Voice disconnected."
                    } else {
                        "Voice could not disconnect. Audio capture is disabled."
                    }
                }
                "join" | "follow" => {
                    if self.join(ctx, guild, bot_id, &mut ctrl).await {
                        ctrl.follow_guild = (name == "follow").then_some(guild.get());
                        if name == "follow" {
                            "Following the host in permitted channels. Saved speaker permissions can resume after the room notice."
                        } else {
                            "Joined the voice channel. Use /consent to allow your transcription, local memory/archive, and configured cloud text, or /consent to revoke."
                        }
                    } else {
                        "Couldn't join. Be in an available voice channel and check the bot's View, Connect, Speak and Send Messages permissions."
                    }
                }
                _ => return,
            }
        };
        let status=status.to_owned();
        let _ = command
            .edit_response(&ctx.http, EditInteractionResponse::new().content(status))
            .await;
    }

    fn revoke_voice(&self, guild: GuildId, bot: Snowflake, requester: Snowflake) -> &'static str {
        let Some(key) = ConsentKey::new(bot,guild.get(),requester) else {
            return "Consent could not be revoked because the bot or account could not be identified.";
        };
        let Ok(mut session) = self.sessions.lock() else { return "Consent could not be revoked."; };
        if let Some(route) = session.route.filter(|route| route.channel.guild == guild.get()) {
            session.set_consent(route, requester, VoiceConsent::None);
            session.revoke_contact_cache(requester);
        }
        if let Some(path) = session.voice_consent_store.as_ref() {
            if voice_consent::deny(path,key).is_err() {
                // Refuse to load any persisted grants until this host is restarted.
                session.persistent_reads_disabled = true;
                return "Your live permission is off, but the saved permission could not be removed from local storage. Ask the host to repair storage and remove it before restarting.";
            }
        }
        if let Ok(mut book)=self.prompts.lock(){book.suppress(guild.get(),requester);}
        "Transcription is off for you now and in future calls in this server. Existing archives are retained. Use /memory clear to remove them in this server."
    }

    fn consent(
        &self, ctx: &Context, guild: GuildId, bot: Snowflake, requester: Snowflake,
        mode: Option<VoiceConsent>, requested: Option<(VoiceRoute,u64)>,
    ) -> &'static str {
        let (Ok(mut session), Some(mode), Some(key)) =
            (self.sessions.lock(), mode, ConsentKey::new(bot,guild.get(),requester)) else {
            return "Consent could not be updated.";
        };
        let Some(route) = session.route else {
            return "Soulbot isn't in an active voice call.";
        };
        let revision = session.consent_revisions.get(&requester).copied().unwrap_or(0);
        if mode == VoiceConsent::None || requested != Some((route,revision)) || session.closing {
            return "The voice session or a consent choice changed. Please try again.";
        }
        if route.channel.guild != guild.get()
            || !account_in_channel(&ctx.cache, route.channel, requester)
            || !account_in_channel(&ctx.cache, route.channel, bot)
            || !can_participate(&ctx.cache, route.channel, bot)
        {
            return "Join Soulbot's voice channel before setting your speech preference.";
        }
        let remembered = if let Some(path) = session.voice_consent_store.clone() {
            session.set_consent(route, requester, VoiceConsent::None);
            if voice_consent::save(&path,key,mode).is_err() {
                return "Transcription is off for you now. The preference could not be saved; ask the host to check local storage.";
            }
            true
        } else { false };
        if !session.set_consent(route, requester, mode) {
            if let Some(path) = session.voice_consent_store.as_ref() { let _ = voice_consent::revoke(path,key); }
            return "Consent could not be updated.";
        }
        match (mode, remembered) {
            (VoiceConsent::All, true) => "Transcription, local conversation memory/archive and configured cloud text are allowed for you in this server, now and in future calls. /consent revokes future processing. Use /consent to revoke and remove your local voice archive in this server.",
            (VoiceConsent::All, false) => "Transcription, local conversation memory/archive and configured cloud text are allowed for you in this call only. /consent revokes future processing.",
            (VoiceConsent::LiveOnly, true) => "Live transcription allowed now and in future calls in this server. No local transcript archive. Use /consent to revoke.",
            (VoiceConsent::LiveAndArchive, true) => "Live transcription and local archiving permitted now and in future calls in this server. Use /consent to revoke.",
            (VoiceConsent::LiveOnly, false) => "Live transcription is on for this call only. This host does not save voice permissions.",
            (VoiceConsent::LiveAndArchive, false) => "Live transcription and local archiving are allowed for this call only. This host does not save voice permissions.",
            _ => "Consent could not be updated.",
        }
    }

    /// The caller has sent notice to this exact room. Recheck the membership and
    /// loaded grant while holding the same lock as /voice-consent off.
    fn restore_voice(&self, ctx: &Context, route: VoiceRoute, bot: Snowflake,
        accounts: impl IntoIterator<Item=Snowflake>, expected: Option<(Snowflake,u64)>) -> Vec<Snowflake> {
        let Ok(mut session) = self.sessions.lock() else { return Vec::new(); };
        if session.closing || session.persistent_reads_disabled || session.route != Some(route)
            || expected.is_some_and(|(account,stamp)| session.consent_revisions.get(&account).copied() != Some(stamp))
            || !account_in_channel(&ctx.cache,route.channel,bot) || !can_participate(&ctx.cache,route.channel,bot) {
            return Vec::new();
        }
        let Some(path) = session.voice_consent_store.clone() else { return Vec::new(); };
        let mut restored=Vec::new();
        for account in accounts {
            let Some(key) = ConsentKey::new(bot, route.channel.guild, account) else { continue; };
            if session.entries.contains_key(&account) || !account_in_channel(&ctx.cache,route.channel,account) {
                continue;
            }
            if let Ok(Some(grant)) = voice_consent::load(&path,key) {
                if grant.scope==VoiceConsent::None{continue;}
                if session.set_consent(route,account,grant.scope){restored.push(account);}
            }
        }
        restored
    }

    fn permitted_route(&self, ctx: &Context, guild: GuildId, bot: Snowflake) -> Option<Channel> {
        let guild = ctx.cache.guild(guild)?;
        let channel_id = guild
            .voice_states
            .get(&UserId::new(self.owner))?
            .channel_id?;
        let channel = Channel {
            guild: guild.id.get(),
            channel: channel_id.get(),
        };
        if !self.discovered && !self.channels.contains(&channel) {
            return None;
        }
        drop(guild);
        can_participate(&ctx.cache, channel, bot).then_some(channel)
    }

    async fn join(
        &self,
        ctx: &Context,
        guild: GuildId,
        bot: Snowflake,
        ctrl: &mut Control,
    ) -> bool {
        if !self.sessions.lock().is_ok_and(|session| !session.closing) { return false; }
        let Some(channel) = self.permitted_route(ctx, guild, bot) else {
            return false;
        };
        if ctrl.connected.is_some_and(|route| {
            route.channel == channel
                && self
                    .sessions
                    .lock()
                    .is_ok_and(|session| session.route == Some(route))
        }) {
            return true;
        }
        if !self.leave(ctrl).await {
            return false;
        }
        if self.permitted_route(ctx, guild, bot) != Some(channel) {
            return false;
        }
        let room = ChannelId::new(channel.channel);
        // Snapshot viewers before the notice. New arrivals get a fresh notice.
        let initial_members = consenting_room_members(&ctx.cache,channel,bot);
        // Notify the room before joining. If an announcement cannot be posted,
        // refuse to start a potentially surprising capture session.
        if room.send_message(&ctx.http, CreateMessage::new().content(
            "Soulbot is joining. Only speakers who explicitly opted in can be transcribed. Your saved consent for this bot and server can resume after this notice. /consent grants transcription, local memory/archive, and configured cloud text for you only. Use /consent at any time to revoke. Leaving stops capture; it does not remove a saved choice. In a quiet room, Soulbot may briefly introduce itself to consenting newcomers or greet a consenting acquaintance; other members do not need to grant consent. Private cross-surface memory is available only to the explicitly linked owner in a consented solo room; group voice never receives private memories. It keeps a session-only contact marker for greetings. Future recognition and names are included in the disclosed consent. Use /consent to manage permissions or /memory clear to erase your data.",
        )).await.is_err() || self.permitted_route(ctx, guild, bot) != Some(channel) {
            return false;
        }
        let route = {
            let Ok(mut session) = self.sessions.lock() else {
                return false;
            };
            if self.discovered && session.policy.set_discovered_voice_target(channel).is_err() {
                return false;
            }
            let Ok(route) = session.policy.join_voice(channel, self.owner, true, true) else {
                return false;
            };
            route
        };
        ctrl.connected = Some(route);
        let target = ChannelId::new(channel.channel);
        // Attach SSRC mapping listeners before the handshake: Discord may
        // announce speakers during connection establishment, not after join().
        let call = self.manager.get_or_insert(guild);
        let mut call = call.lock().await;
        let capture = Arc::new(FrameCapture {
            route,
            sessions: Arc::clone(&self.sessions),
            cache: Arc::clone(&ctx.cache),
            bot,
            frames: self.frames.clone(),
            speakers: Mutex::default(),
            decoders:Mutex::default(),
            counters: Arc::clone(&self.counters),
            driver_valid: AtomicBool::new(true),
        });
        for event in [
            CoreEvent::SpeakingStateUpdate,
            CoreEvent::ClientDisconnect,
            CoreEvent::RtpPacket,
            CoreEvent::DriverDisconnect,
            CoreEvent::DriverReconnect,
        ] {
            call.add_global_event(Event::Core(event), CaptureHandler(Arc::clone(&capture)));
        }
        drop(call);
        if !matches!(tokio::time::timeout(Duration::from_secs(15),self.manager.join(guild,target)).await, Ok(Ok(_))) {
            self.leave(ctrl).await;
            return false;
        }
        if self.permitted_route(ctx,guild,bot)!=Some(channel) {
            self.leave(ctrl).await;
            return false;
        }
        let activated = self.sessions.lock().is_ok_and(|mut session| {
            if session.closing || !capture.driver_valid.load(Ordering::Acquire) { return false; }
            self.counters.reset();
            session.route = Some(route);
            session.room_cache=Some((Arc::clone(&ctx.cache),bot));
            session.room_http=Some(Arc::clone(&ctx.http));
            session.refresh_social(Instant::now());
            true
        });
        if activated {
            // Voice handshake and Serenity's cache update are separate
            // events. A fast join used to try restoring persisted consent
            // before the bot appeared in cache, permanently skipping it.
            // Wait briefly for the authenticated current membership; no
            // permissions or announced cohort are guessed.
            let _=tokio::time::timeout(Duration::from_secs(2),async{
                while !account_in_channel(&ctx.cache,route.channel,bot){
                    if !self.sessions.lock().is_ok_and(|session|session.route==Some(route)&&!session.closing){break;}
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }).await;
            let restored=self.restore_voice(ctx,route,bot,initial_members.iter().copied(),None);
            for account in initial_members {self.prompt_consent(ctx,route,bot,account);}
            let _contact=self.contact_ops.lock().await;
            for account in restored {self.load_familiarity(account).await;}
        }
        else { self.leave(ctrl).await; }
        activated
    }

    async fn leave(&self, ctrl: &mut Control) -> bool {
        let Some(route) = ctrl.connected else {
            return true;
        };
        if let Ok(mut session) = self.sessions.lock() {
            session.disconnect(route);
        }
        let guild = GuildId::new(route.channel.guild);
        if let Some(call) = self.manager.get(guild) {
            call.lock().await.stop();
            if !matches!(tokio::time::timeout(Duration::from_secs(5),self.manager.remove(guild)).await, Ok(Ok(()))) {
                return false;
            }
        }
        ctrl.connected = None;
        true
    }

    pub(crate) async fn guild_removed(&self, guild: GuildId) {
        if let Ok(mut session) = self.sessions.lock() {
            if let Some(route) = session.route.filter(|r| r.channel.guild == guild.get()) {
                session.disconnect(route);
            }
        }
        let mut ctrl = self.ctrl.lock().await;
        if ctrl.follow_guild == Some(guild.get()) { ctrl.follow_guild = None; }
        if ctrl.connected.is_some_and(|r| r.channel.guild == guild.get()) {
            self.leave(&mut ctrl).await;
        }
    }

    pub(crate) async fn on_voice_state(
        &self,
        ctx: &Context,
        old: Option<VoiceState>,
        new: VoiceState,
        bot: Snowflake,
    ) {
        let Some(guild) = new.guild_id else { return };
        if old
            .as_ref()
            .is_some_and(|prior| prior.channel_id == new.channel_id)
        {
            return;
        }
        let user = new.user_id.get();
        // Invalidate queued captures synchronously, before waiting for a network operation.
        if let Ok(mut session) = self.sessions.lock() {
            if let Some(route) = session
                .route
                .filter(|route| route.channel.guild == guild.get())
            {
                let channel = ChannelId::new(route.channel.channel);
                if new.channel_id == Some(channel)
                    || old.as_ref().is_none_or(|old| old.channel_id == Some(channel))
                {
                    if session.entries.contains_key(&user)||user==bot||user==self.owner{session.invalidate_room_scope(route);}
                    session.refresh_social(Instant::now());
                }
                if new.channel_id != Some(channel) {
                    if user == bot || user == self.owner {
                        session.disconnect(route);
                    } else {
                        session.set_consent(route, user, VoiceConsent::None);
                    }
                }
            }
        }
        if user != self.owner && user != bot {
            let pending = self.sessions.lock().ok().and_then(|mut session| {
                let route = session.route.filter(|route| route.channel.guild == guild.get()
                    && new.channel_id == Some(ChannelId::new(route.channel.channel)))?;
                let key = ConsentKey::new(bot,guild.get(),user)?;
                if session.persistent_reads_disabled { return None; }
                let path = session.voice_consent_store.as_ref()?;
                let grant=voice_consent::load(path,key).ok().flatten()?;
                if grant.scope==VoiceConsent::None{return None;}
                if !session.set_consent(route,user,VoiceConsent::None) { return None; }
                Some((route,session.stamp))
            });
            if let Some((route,stamp)) = pending {
                let notice = CreateMessage::new().content(
                    "Soulbot voice is active. Only explicitly opted-in speakers may be transcribed. A saved choice after rejoining may allow live transcription or also a local archive. Use /consent at any time to revoke.",
                );
                if ChannelId::new(route.channel.channel).send_message(&ctx.http,notice).await.is_ok() {
                    let restored=self.restore_voice(ctx,route,bot,[user],Some((user,stamp)));
                    let _contact=self.contact_ops.lock().await;
                    for account in restored {self.load_familiarity(account).await;}
                }
            }
            let route=self.sessions.lock().ok().and_then(|s|s.route.filter(|r|r.channel.guild==guild.get()&&new.channel_id==Some(ChannelId::new(r.channel.channel))));
            if let Some(route)=route{self.prompt_consent(ctx,route,bot,user);}
            return;
        }
        let mut ctrl = self.ctrl.lock().await;
        if user == bot {
            let needs_leave = ctrl.connected.is_some_and(|route| {
                route.channel.guild == guild.get()
                    && new.channel_id != Some(ChannelId::new(route.channel.channel))
                    && !account_in_channel(&ctx.cache, route.channel, bot)
            });
            if needs_leave {
                self.leave(&mut ctrl).await;
            }
            return;
        }
        if ctrl.follow_guild == Some(guild.get()) {
            if !self.join(ctx, guild, bot, &mut ctrl).await {
                self.leave(&mut ctrl).await;
            }
        } else if ctrl.connected.is_some_and(|route| {
            route.channel.guild == guild.get()
                && !account_in_channel(&ctx.cache, route.channel, self.owner)
        }) {
            self.leave(&mut ctrl).await;
        }
    }
}

struct CaptureHandler(Arc<FrameCapture>);

#[async_trait]
impl EventHandler for CaptureHandler {
    async fn act(&self, event: &EventContext<'_>) -> Option<Event> {
        self.0.act(event).await
    }
}

fn parse_consent(value: &str) -> Option<VoiceConsent> {
    match value {
        "off" => Some(VoiceConsent::None),
        "live" => Some(VoiceConsent::LiveOnly),
        "archive" => Some(VoiceConsent::LiveAndArchive),
        "all" => Some(VoiceConsent::All),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_surface_only_contains_consent_connection_and_clear(){
        let commands=VoiceRuntime::commands();
        assert_eq!(commands.len(),4);
        for (command,name) in commands.iter().zip(["join","leave","follow","consent"]){
            let details=format!("{command:?}");
            assert!(details.contains(&format!("name: \"{name}\"")));
            assert!(details.contains("options: []"));
        }
        let memory=format!("{:?}",crate::memory::registration());
        assert!(memory.contains("name: \"memory\"")&&memory.contains("name: \"clear\""));
        for retired in ["ask","disable","enable","forget","names-enable","names-disable","names-review","save","review"]{
            assert!(!memory.contains(&format!("name: \"{retired}\"")));
        }
        for name in ["join","leave","follow","consent","memory"]{assert!(VoiceRuntime::matches(name));}
        for name in ["ask","voice","voice-consent","voice-familiarity","memory-ask","names"]{assert!(!VoiceRuntime::matches(name));}
    }
    const CHANNEL: Channel = Channel {
        guild: 10,
        channel: 100,
    };

    #[test]
    fn silent_background_audio_does_not_create_group_activity(){
        assert!(!audible_group_pcm(&[0;960]));assert!(!audible_group_pcm(&[80;960]));assert!(audible_group_pcm(&[1200;960]));
    }
    #[test]
    fn cloud_owner_requires_current_solo_owner_consent_and_roster_epoch(){
        let (owner,disconnect,newcomer)=test_audio_frame_as(1,1);
        assert!(owner.cloud_owner_now());
        assert!(owner.same_cloud_scope(&owner.test_next()));
        newcomer();
        assert!(!owner.cloud_owner_now());
        assert!(!owner.same_cloud_scope(&owner.test_next()));
        disconnect();
        assert!(!owner.cloud_owner_now());
        let (other,_,_)=test_audio_frame_as(1,2);
        assert!(other.solo_peer_now());
        assert!(!other.cloud_owner_now());
        let (group,_,_)=test_audio_frame_as(2,1);
        assert!(!group.cloud_owner_now());
        let (unknown,_,_)=test_audio_frame_as(0,1);
        assert!(!unknown.cloud_owner_now());
    }
    #[test]
    fn targeted_prompt_is_one_per_session_and_actor_bound(){
        let (frame,_,_)=test_audio_frame(2);let route=frame.route;
        let mut book=PromptBook::default();let prompt=book.reserve(route,9,2,7,123).unwrap();
        assert_eq!(book.find(2,123),Some(prompt));assert!(book.find(3,123).is_none());
        assert!(prompt.current(Some(route),7,false));
        assert!(!prompt.current(Some(route),8,false)); // slash consent/revoke supersedes old button
        assert!(!prompt.current(None,7,false));assert!(!prompt.current(Some(route),7,true));
        assert!(book.reserve(route,9,2,7,456).is_none());book.suppress(route.channel.guild,2);
        assert!(book.find(2,123).is_none());assert!(book.reserve(route,9,2,8,456).is_none());
    }
    #[test]
    fn greeting_cloud_is_explicit_in_mixed_room_and_rejected_for_legacy_group(){
        for (count,legacy) in [(4,false),(4,true),(20,false),(20,true),(32,false),(32,true),(64,false),(64,true)]{
            let frames=test_simulated_room(count,legacy,false);let frame=&frames[0];
            let mut session=frame.sessions.lock().unwrap();let now=Instant::now()+Duration::from_secs(2);
            let consent=session.current_consent(frame.route,now);
            let ticket=session.social.reserve(now,&consent).unwrap();
            assert!(ticket.members.len()<count);
            assert_eq!(session.greeting_cloud_scope(&ticket),!legacy);
        }
    }
    #[test]
    fn mixed_consent_only_accepted_speakers_eligible_and_cloud(){
        let (old,_,_)=test_audio_frame_as(2,1);let full=old.test_all_consent();
        full.test_revoke_peer(3);
        let accepted=full.test_group_peer(1);
        assert_eq!(accepted.consent_now(),VoiceConsent::All);
        assert!(accepted.consented_group_now().is_some());
        assert!(accepted.cloud_group_now());
        assert!(accepted.cloud_speaker_now());
        let session=accepted.sessions.lock().unwrap();
        assert!(!session.entries.contains_key(&3));
        assert_eq!(session.consent(accepted.route,3),VoiceConsent::None);
    }
    #[test]
    fn raw_rtp_extension_and_transport_dave_tail_decode_real_opus_exactly_once(){
        let mut encoder=opus2::Encoder::new(48000,opus2::Channels::Stereo,opus2::Application::Voip).unwrap();
        let mut opus=vec![0u8;4000];let frame=(0..1920).map(|i|((i as f64*0.071).sin()*9000.0) as i16).collect::<Vec<_>>();
        let count=encoder.encode(&frame,&mut opus).unwrap();opus.truncate(count);
        assert!(!opus.is_empty());
        // RTP v2, X=1, Opus payload type, sequence 1, SSRC 7. A real
        // RFC 5285-style extension preamble and one 32-bit extension word.
        let mut packet=vec![0x90,0x78,0,1,0,0,0,0,0,0,0,7,0xbe,0xde,0,1,0x10,0x09,0,0];
        packet.extend_from_slice(&opus);
        // Songbird counts transport nonce/tag and already-decrypted DAVE
        // trailing bytes as an end byte count. This fixture simulates that
        // output contract, not DAVE authentication itself.
        let tail=31usize;packet.extend(std::iter::repeat_n(0xaa,tail));
        let rtp=RtpPacket::new(&packet).unwrap();let payload=decrypted_opus_payload(&rtp,8,tail).unwrap();
        assert_eq!(payload,&opus);
        // Reproduce the shipped regression on the same real encoded bytes.
        use discortp::{PacketSize,rtp::RtpExtensionPacket};
        let previously_double_skipped=RtpExtensionPacket::new(payload).and_then(|ext|payload.get(ext.packet_size()..));
        assert_ne!(previously_double_skipped,Some(opus.as_slice()));
        let mut decoders=BTreeMap::new();
        let pcm=decode_speaker(&mut decoders,rtp.get_ssrc(),2,1,rtp.get_sequence().into(),payload).unwrap();
        assert_eq!(pcm.len(),1920);assert!(pcm.iter().any(|sample|sample.abs()>100));
        assert!(decrypted_opus_payload(&rtp,0,tail).is_none()); // decrypt fallback
        assert!(decrypted_opus_payload(&rtp,4,tail).is_none()); // incomplete offset
        assert!(decrypted_opus_payload(&rtp,8,usize::MAX).is_none());
        assert!(decrypted_opus_payload(&rtp,8,tail+count).is_none());
        // Ordinary RTP without extensions must not skip the Opus TOC.
        let mut plain=packet[..12].to_vec();plain[0]=0x80;plain.extend_from_slice(&opus);plain.extend(std::iter::repeat_n(0xaa,tail));
        let rtp=RtpPacket::new(&plain).unwrap();assert_eq!(decrypted_opus_payload(&rtp,0,tail),Some(opus.as_slice()));
        assert!(decrypted_opus_payload(&rtp,4,tail).is_none());
    }
    #[test]
    fn selective_opus_decoder_handles_sequence_and_generation(){
        let mut encoder=opus2::Encoder::new(48000,opus2::Channels::Stereo,opus2::Application::Voip).unwrap();
        let mut packet=vec![0u8;4000];let frame=vec![1600i16;1920];
        let count=encoder.encode(&frame,&mut packet).unwrap();packet.truncate(count);
        let mut decoders=BTreeMap::new();
        assert!(decode_speaker(&mut decoders,5,2,1,1,&packet).is_some());
        assert!(decode_speaker(&mut decoders,5,2,1,1,&packet).is_none());
        assert!(decode_speaker(&mut decoders,5,2,2,1,&packet).is_some());
        assert_eq!(decoders.get(&5).unwrap().stamp,2);
    }
    #[test]
    fn codec_slots_cover_verified_roster_and_rotate_for_later_speaker(){
        let mut encoder=opus2::Encoder::new(48000,opus2::Channels::Stereo,opus2::Application::Voip).unwrap();
        let mut packet=vec![0u8;4000];let frame=vec![1600i16;1920];
        let count=encoder.encode(&frame,&mut packet).unwrap();packet.truncate(count);
        let mut decoders=BTreeMap::new();
        for id in 1..=MAX_VERIFIED_HUMANS as u32{
            assert!(decode_speaker(&mut decoders,id,id as u64,1,1,&packet).is_some());
        }
        let next=MAX_VERIFIED_HUMANS as u32+1;
        assert!(decode_speaker(&mut decoders,next,next as u64,1,1,&packet).is_some());
        assert_eq!(decoders.len(),MAX_VERIFIED_HUMANS);
        assert!(decoders.contains_key(&next));
    }
    #[test]
    fn loaded_durable_contact_requires_current_consent_and_revoke_invalidates_greeting(){
        let mut policy=DiscordPolicy::new(0,1,[10],[CHANNEL]);
        let route=policy.join_voice(CHANNEL,1,true,true).unwrap();
        let mut session=Session{owner:1,policy,route:Some(route),entries:BTreeMap::new(),stamp:0,closing:false,
            social:SocialState::default(),room_cache:None,room_http:None,contact_store:None,contact_revisions:BTreeMap::new(),contact_epoch:0,voice_consent_store:None,persistent_reads_disabled:false,output_muted:false,active_reply:None,active_greeting:None,consent_revisions:BTreeMap::new()};
        let account=3;
        let now=Instant::now();
        session.social.observe(route,Some([account].into_iter().collect()),now);
        let marker=ContactMarker{enabled:true,known:true,revision:9};
        session.apply_marker(account,route,0,0,Some(marker));
        assert!(session.contact_revisions.is_empty());
        assert!(session.set_consent(route,account,VoiceConsent::LiveOnly));
        let stamp=session.stamp;
        session.apply_marker(account,route,stamp,0,Some(marker));
        assert_eq!(session.contact_revisions.get(&account),Some(&9));
        let people=[account].into_iter().collect();
        let ticket=session.social.reserve(now+Duration::from_secs(2),&people).unwrap();
        assert_eq!(ticket.kind,crate::social::GreetingKind::WelcomeBack);
        session.revoke_contact_cache(account);
        assert!(!session.social.allowed(&ticket,&people));
        assert!(session.contact_revisions.is_empty());
        session.apply_marker(account,route,stamp,0,Some(marker)); // old async read
        assert!(session.contact_revisions.is_empty());
        assert!(session.set_consent(route,account,VoiceConsent::None));
        session.apply_marker(account,route,stamp,session.contact_epoch,Some(marker)); // old live grant
        assert!(session.contact_revisions.is_empty());
    }
    #[test]
    fn persona_fence_revokes_old_audio_and_familiarity_but_preserves_the_voice_route_and_consent(){
        let (runtime,endpoint,_frames)=VoiceRuntime::new(1,&[10].into_iter().collect(),VoiceConfig {channels:[CHANNEL].into_iter().collect()});
        let (route,stamp)={
            let mut session=runtime.sessions.lock().unwrap();
            let route=session.policy.join_voice(CHANNEL,1,true,true).unwrap();
            session.route=Some(route);
            assert!(session.set_consent(route,3,VoiceConsent::LiveOnly));
            session.contact_revisions.insert(3,9);
            (route,session.stamp)
        };
        let old=VoiceFrame {source:CHANNEL,speaker:3,pcm:vec![],captured_at:Instant::now(),route,sessions:runtime.sessions.clone(),stamp,solo_epoch:None,group_epoch:None};
        assert_eq!(old.consent_now(),VoiceConsent::LiveOnly);
        endpoint.fence_persona_switch();
        assert_eq!(old.consent_now(),VoiceConsent::None);
        assert!(endpoint.diagnostics().route_active);
        {
            let session=runtime.sessions.lock().unwrap();
            assert!(session.contact_revisions.is_empty());
            assert_eq!(session.consent(route,3),VoiceConsent::LiveOnly);
        }
        runtime.sessions.lock().unwrap().disconnect(route);
        assert!(!endpoint.diagnostics().route_active);
    }

    #[test]
    fn room_display_labels_are_bounded_and_unknown_cache_stays_unknown(){
        assert_eq!(display_label("Voice\nRoom\u{202e}"),Some("Voice Room".into()));
        assert_eq!(display_label("\u{200b}\n"),None);
        assert!(display_label(&"é".repeat(900)).unwrap().chars().count()<=128);
        let (frame,_)=test_frame();
        assert_eq!(frame.room_metadata(),None);
    }

    #[test]
    fn active_route_is_known_before_first_microphone_packet(){
        let (runtime,endpoint,_frames)=VoiceRuntime::new(1,&[10].into_iter().collect(),VoiceConfig {channels:[CHANNEL].into_iter().collect()});
        assert_eq!(endpoint.current_route(),None);
        let route={
            let mut session=runtime.sessions.lock().unwrap();
            let route=session.policy.join_voice(CHANNEL,1,true,true).unwrap();
            session.route=Some(route);route
        };
        assert_eq!(endpoint.current_route(),Some(route));
        runtime.sessions.lock().unwrap().disconnect(route);
        assert_eq!(endpoint.current_route(),None);
    }

    #[test]
    fn diagnostics_never_display_totals_from_a_closed_route() {
        let (runtime,endpoint,_frames) = VoiceRuntime::new(1,&[10].into_iter().collect(),VoiceConfig {channels:[CHANNEL].into_iter().collect()});
        runtime.counters.speaking_packets.fetch_add(7,Ordering::Relaxed);
        assert!(!endpoint.diagnostics().route_active);
        assert_eq!(endpoint.diagnostics().speaking_packets,0);
        let route = {
            let mut session = runtime.sessions.lock().unwrap();
            let route = session.policy.join_voice(CHANNEL,1,true,true).unwrap();
            runtime.counters.reset();
            session.route = Some(route);
            route
        };
        assert!(endpoint.diagnostics().route_active);
        assert_eq!(endpoint.diagnostics().speaking_packets,0);
        runtime.counters.speaking_packets.fetch_add(2,Ordering::Relaxed);
        assert_eq!(endpoint.diagnostics().speaking_packets,2);
        runtime.sessions.lock().unwrap().disconnect(route);
        assert!(!endpoint.diagnostics().route_active);
        assert_eq!(endpoint.diagnostics().speaking_packets,0);
    }

    #[test]
    fn old_pcm_cannot_become_eligible_after_reconsenting() {
        let mut policy = DiscordPolicy::new(0, 1, [10], [CHANNEL]);
        let route = policy.join_voice(CHANNEL, 1, true, true).unwrap();
        let sessions = Arc::new(Mutex::new(Session {
            owner:1,
            policy,
            route: Some(route),
            entries: BTreeMap::new(),
            stamp: 0,
            closing: false,
            social:SocialState::default(),
            room_cache:None,room_http:None,
            contact_store:None,
            contact_revisions:BTreeMap::new(),
            contact_epoch:0,
            voice_consent_store:None,
            persistent_reads_disabled:false,
            output_muted:false,active_reply:None,
            active_greeting:None,
            consent_revisions:BTreeMap::new(),
        }));
        let record = |consent, sessions: &Arc<Mutex<Session>>| {
            let mut session = sessions.lock().unwrap();
            assert!(session.set_consent(route, 3, consent));
            session.stamp
        };
        let stamp = record(VoiceConsent::LiveOnly, &sessions);
        let frame = VoiceFrame {
            source: CHANNEL,
            speaker: 3,
            pcm: vec![1, 2],
            captured_at:Instant::now(),
            route,
            sessions: sessions.clone(),
            stamp,
            solo_epoch:None,
            group_epoch:None,
        };
        assert_eq!(frame.consent_now(), VoiceConsent::LiveOnly);
        record(VoiceConsent::None, &sessions);
        assert_eq!(frame.consent_now(), VoiceConsent::None);
        record(VoiceConsent::LiveAndArchive, &sessions);
        assert_eq!(frame.consent_now(), VoiceConsent::None);
        let current = VoiceFrame {
            stamp: sessions.lock().unwrap().stamp,
            ..frame
        };
        assert_eq!(current.consent_now(), VoiceConsent::LiveAndArchive);
        sessions.lock().unwrap().disconnect(route);
        assert_eq!(current.consent_now(), VoiceConsent::None);
    }

    #[test]
    fn explicit_off_revokes_queued_frames_and_removes_only_the_exact_saved_grant() {
        let (runtime, endpoint, _) = VoiceRuntime::new(1,&[10].into_iter().collect(),VoiceConfig {channels:[CHANNEL].into_iter().collect()});
        let root = std::env::temp_dir().join(format!("soulbot-revoke-test-{}",std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        endpoint.set_voice_consent_store(root.clone());
        let key = ConsentKey::new(5,10,3).unwrap();
        let other = ConsentKey::new(5,10,4).unwrap();
        voice_consent::save(&root,key,VoiceConsent::LiveAndArchive).unwrap();
        voice_consent::save(&root,other,VoiceConsent::LiveOnly).unwrap();
        let (route,stamp) = {
            let mut s = runtime.sessions.lock().unwrap();
            let route = s.policy.join_voice(CHANNEL,1,true,true).unwrap();
            s.route = Some(route);
            assert!(s.set_consent(route,3,VoiceConsent::LiveAndArchive));
            (route,s.stamp)
        };
        let frame = VoiceFrame {source:CHANNEL,speaker:3,pcm:vec![0,0],captured_at:Instant::now(),route,
            sessions:Arc::clone(&runtime.sessions),stamp,solo_epoch:None,group_epoch:None};
        assert_eq!(frame.consent_now(), VoiceConsent::LiveAndArchive);
        assert!(runtime.revoke_voice(GuildId::new(10),5,3).contains("off for you now"));
        assert_eq!(frame.consent_now(), VoiceConsent::None);
        assert_eq!(voice_consent::load(&root,key).unwrap().map(|grant|grant.scope),Some(VoiceConsent::None));
        assert_eq!(voice_consent::load(&root,other).unwrap().unwrap().scope,VoiceConsent::LiveOnly);
        runtime.sessions.lock().unwrap().disconnect(route);
        assert!(runtime.revoke_voice(GuildId::new(10),5,4).contains("off for you now"));
        assert_eq!(voice_consent::load(&root,other).unwrap().map(|grant|grant.scope),Some(VoiceConsent::None));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn contextual_ticket_cannot_survive_any_participants_consent_revocation() {
        let (frame,_,_) = test_audio_frame(2);
        let ticket = frame.quiet_group_now().unwrap();
        {
            let mut session = frame.sessions.lock().unwrap();
            assert!(session.set_consent(frame.route,3,VoiceConsent::None));
        }
        assert_eq!(frame.quiet_group_now(),None);
        {
            let mut session = frame.sessions.lock().unwrap();
            assert!(session.set_consent(frame.route,3,VoiceConsent::LiveOnly));
            // Even once the restored preference is live, an old frame cannot
            // produce another ticket with its stale room generation.
            session.entries.get_mut(&3).unwrap().capture_after = Instant::now() - Duration::from_secs(2);
        }
        assert_ne!(frame.quiet_group_now(),Some(ticket));
        assert_eq!(frame.quiet_group_now(),None);
    }

    #[test]
    fn summary_scope_cannot_survive_revoke_reconsent_or_route_change(){
        let (frame,disconnect,_)=test_audio_frame(1);
        assert!(frame.same_consent_generation(&frame));
        assert!(frame.sessions.lock().unwrap().summary_authorized(&frame));
        {
            let mut session=frame.sessions.lock().unwrap();
            assert!(session.set_consent(frame.route,frame.speaker,VoiceConsent::None));
            assert!(session.set_consent(frame.route,frame.speaker,VoiceConsent::LiveOnly));
            assert!(!session.summary_authorized(&frame));
        }
        assert!(!frame.same_consent_generation(&frame));
        disconnect();
        assert!(!frame.sessions.lock().unwrap().summary_authorized(&frame));
    }

    #[tokio::test]
    async fn summary_post_rejects_foreign_or_unconnected_route_before_http(){
        let (_,endpoint,_)=VoiceRuntime::discovered(1);
        let (frame,_,_)=test_audio_frame(1);
        let request=crate::voice_actions::requested_summary("Manda un riassunto in chat").unwrap();
        assert_eq!(endpoint.post_voice_summary(&frame,&AtomicBool::new(false),request,"Riepilogo.").await,SummaryPost::Denied);
    }

    #[tokio::test]
    async fn gateway_readiness_requires_authenticated_ready_signal(){
        let (runtime,endpoint,_frames)=VoiceRuntime::discovered(1);
        assert!(tokio::time::timeout(Duration::from_millis(5),endpoint.wait_gateway_ready()).await.is_err());
        runtime.mark_gateway_ready();
        assert!(endpoint.wait_gateway_ready().await);
        assert_eq!(endpoint.diagnostics().queued_frames,0);
    }
    #[test]
    fn diagnostics_only_count_transport_totals(){
        let counters=VoiceCounters::default();
        counters.speaking_packets.fetch_add(3,Ordering::Relaxed);
        counters.unknown_speakers.fetch_add(1,Ordering::Relaxed);
        counters.eligible_packets.fetch_add(2,Ordering::Relaxed);
        counters.decoded_packets.fetch_add(1,Ordering::Relaxed);
        counters.queued_frames.fetch_add(1,Ordering::Relaxed);
        let d=counters.snapshot();
        assert_eq!((d.speaking_packets,d.unknown_speakers,d.eligible_packets,d.decoded_packets,d.queued_frames),(3,1,2,1,1));
    }
    #[test]
    fn consent_is_explicit_and_unrecognized_values_do_not_opt_in() {
        assert_eq!(parse_consent("off"), Some(VoiceConsent::None));
        assert_eq!(parse_consent("live"), Some(VoiceConsent::LiveOnly));
        assert_eq!(parse_consent("archive"), Some(VoiceConsent::LiveAndArchive));
        assert_eq!(parse_consent("yes"), None);
    }
}

#[cfg(test)]
pub(crate) fn test_frame() -> (Arc<VoiceFrame>, impl Fn()) {
    let (frame,disconnect,_) = test_frame_with_roster(false);
    (frame,disconnect)
}

#[cfg(test)]
pub(crate) fn test_frame_with_roster(solo:bool) -> (Arc<VoiceFrame>, impl Fn(), impl Fn()) {
    test_audio_frame(if solo { 1 } else { 0 })
}
#[cfg(test)]
pub(crate) fn test_audio_frame(humans:usize) -> (Arc<VoiceFrame>, impl Fn(), impl Fn()) {
    test_audio_frame_as(humans,2)
}
#[cfg(test)]
pub(crate) fn test_simulated_room(total:usize,mixed_legacy:bool,accept_all:bool)->Vec<Arc<VoiceFrame>>{
    let (seed,_,_)=test_audio_frame_as(2,1);let mut session=seed.sessions.lock().unwrap();
    let old=session.entries.keys().copied().collect::<Vec<_>>();
    for user in old{assert!(session.set_consent(seed.route,user,VoiceConsent::None));}
    let members=(1..=total as u64).collect::<BTreeSet<_>>();
    let past=Instant::now()-Duration::from_secs(2);
    session.social.clear_room();
    let allowed=(1..=total as u64).filter(|id|accept_all||*id==1||(*id%3!=0&&*id!=total as u64)).collect::<Vec<_>>();
    for id in &allowed{
        let mode=if mixed_legacy&&*id==2{VoiceConsent::LiveOnly}else{VoiceConsent::All};
        assert!(session.set_consent(seed.route,*id,mode));
        session.entries.get_mut(id).unwrap().capture_after=past;
    }
    for id in 1..=total as u64{assert_eq!(session.entries.contains_key(&id),allowed.contains(&id));}
    session.social.observe(seed.route,Some(members),past);
    // Consent activation changes the greeting clock; voice simulation
    // starts after its deterministic quiet interval.
    session.social.activity(seed.route,past);
    allowed.into_iter().map(|speaker|Arc::new(VoiceFrame{source:seed.source,speaker,pcm:vec![],captured_at:Instant::now(),route:seed.route,
        sessions:Arc::clone(&seed.sessions),stamp:session.entries.get(&speaker).unwrap().stamp,solo_epoch:session.social.solo_epoch(seed.route,speaker),
        group_epoch:session.social.group_epoch(seed.route,speaker)})).collect()
}

#[cfg(test)]
pub(crate) fn test_audio_frame_as(humans:usize,speaker:Snowflake) -> (Arc<VoiceFrame>, impl Fn(), impl Fn()) {
    let source = Channel {
        guild: 10,
        channel: 100,
    };
    let mut policy = DiscordPolicy::new(0, 1, [10], [source]);
    let route = policy.join_voice(source, 1, true, true).unwrap();
    let mut state = Session {
        owner:1,
        policy,
        route: Some(route),
        entries: BTreeMap::new(),
        stamp: 0,
        closing: false,
        social:SocialState::default(),
        room_cache:None,room_http:None,
        contact_store:None,
        contact_revisions:BTreeMap::new(),
        contact_epoch:0,
        voice_consent_store:None,
            persistent_reads_disabled:false,
        output_muted:false,active_reply:None,
            active_greeting:None,
            consent_revisions:BTreeMap::new(),
    };
    assert!(state.set_consent(route, speaker, VoiceConsent::LiveOnly));
    if humans >= 2 { assert!(state.set_consent(route,3,VoiceConsent::LiveOnly)); }
    let stamp = state.entries.get(&speaker).unwrap().stamp;
    let past = Instant::now() - Duration::from_secs(2);
    for entry in state.entries.values_mut() { entry.capture_after = past; }
    match humans {
        1 => state.social.observe(route,Some([speaker].into_iter().collect()),past),
        2 => state.social.observe(route,Some([speaker,3].into_iter().collect()),past),
        _ => {}
    }
    let solo_epoch = state.social.solo_epoch(route,speaker);
    let group_epoch = state.social.group_epoch(route,speaker);
    let sessions = Arc::new(Mutex::new(state));
    let frame = Arc::new(VoiceFrame {
        source,
        speaker,
        pcm: vec![],
        captured_at:Instant::now(),
        route,
        sessions: sessions.clone(),
        stamp,
        solo_epoch,
        group_epoch,
    });
    let joined = Arc::clone(&sessions);
    let simulate_join = move || {
        let mut session = joined.lock().unwrap();
        if humans >= 2 {
            session.social.activity(route,Instant::now());
        } else {
            session.invalidate_room_scope(route);
            session.social.observe(route,Some([speaker,3].into_iter().collect()),Instant::now());
        }
    };
    let disconnect = move || sessions.lock().unwrap().disconnect(route);
    (frame, disconnect, simulate_join)
}
