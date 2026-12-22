//! Voice transport for a self-hosted application account. Songbird owns all
//! Discord voice signaling, packet handling, codecs and encryption.

use crate::social::{GreetingTicket,QuietGroup,SocialState};
use crate::voice_actions::{SummaryRequest,bounded_summary,PostRequest,PostDestination};
use crate::voice_consent::{self, Key as ConsentKey};
use crate::memory::{ContactIdentity,ContactMarker,MemoryGateway};
use serenity::all::{
    Cache, Http, ChannelId, ChannelType, CommandDataOptionValue, CommandInteraction, CommandOptionType,
    Context, CreateCommand, CreateCommandOption, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditInteractionResponse, GuildId, Permissions,
    UserId, VoiceState,
};
use serenity::async_trait;
use songbird::driver::DecodeMode;
use songbird::{CoreEvent, Event, EventContext, EventHandler, Songbird};
use soulbot_core::discord::{Channel, Destination, DiscordPolicy, Snowflake, VoiceConsent, VoiceRoute};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicBool,AtomicU64, Ordering}};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex};

const FRAME_QUEUE: usize = 100;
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
    pub(crate) fn test_next(&self)->Arc<Self>{
        Arc::new(Self{source:self.source,speaker:self.speaker,pcm:Vec::new(),captured_at:Instant::now(),route:self.route,
            sessions:Arc::clone(&self.sessions),stamp:self.stamp,solo_epoch:self.solo_epoch,group_epoch:self.group_epoch})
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
        self.social.invalidate_scope(route);
        self.stop_contextual_reply();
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
    /// succeeded, and every present human has opted in. No audio analysis
    /// or private facts are needed for a greeting.
    pub(crate) fn reserve_greeting(&self,now:Instant)->Option<GreetingAuthorization>{
        let mut session=self.sessions.lock().ok()?;
        if session.closing{return None;}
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
        if session.closing||session.route!=Some(auth.ticket.route){return false;}
        session.refresh_social(now);
        let consent=session.current_consent(auth.ticket.route,now);
        auth.stamps.len()==auth.ticket.members.len()&&auth.stamps.iter().all(|(id,stamp)|
            session.entries.get(id).is_some_and(|entry|entry.stamp==*stamp))&&
            session.social.allowed(&auth.ticket,&consent)
    }
    pub(crate) fn greeting_cloud_owner_now(&self,auth:&GreetingAuthorization)->bool {
        let owner=match self.sessions.lock(){Ok(session)=>session.owner,Err(_)=>return false};
        owner!=0&&auth.ticket.members.len()==1&&auth.ticket.members.contains(&owner)&&
            self.greeting_allowed(auth,Instant::now())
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
        if cancelled.load(Ordering::Acquire)||session.closing||session.route!=Some(route)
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
        if session.closing || session.route != Some(route)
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

struct FrameCapture {
    route: VoiceRoute,
    sessions: Arc<Mutex<Session>>,
    cache: Arc<Cache>,
    bot: Snowflake,
    frames: mpsc::Sender<VoiceFrame>,
    speakers: Mutex<BTreeMap<u32, Snowflake>>,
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
        if people.len()>3{return None;}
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
                        session.invalidate_room_scope(self.route);
                        session.set_consent(self.route, user, VoiceConsent::None);
                    }
                }
            }
            EventContext::VoiceTick(tick) => {
                if !self.driver_valid.load(Ordering::Acquire) || !account_in_channel(&self.cache, self.route.channel, self.bot)
                    || !can_participate(&self.cache, self.route.channel, self.bot)
                {
                    return None;
                }
                let Ok(speakers) = self.speakers.lock() else {
                    return None;
                };
                let Ok(mut session) = self.sessions.lock() else {
                    return None;
                };
                if session.closing || session.route != Some(self.route)
                    || !self.driver_valid.load(Ordering::Acquire) { return None; }
                self.counters.ticks.fetch_add(1,Ordering::Relaxed);
                self.counters.speaking_packets.fetch_add(
                    tick.speaking.values().filter(|data|data.packet.is_some()).count() as u64,Ordering::Relaxed);
                // Known consented speakers may send continuous near-silent
                // packets. Only their audible acoustic frames delay a new
                // group opportunity. Unknown/unconsented speakers are counted
                // conservatively by metadata, never by inspecting their PCM.
                // Activity alone does not cut an admitted reply; semantic ASR
                // interruption or actual scope revocation owns that decision.
                if tick.speaking.iter().any(|(ssrc,data)|{
                    if data.packet.is_none(){return false;}
                    let Some(&speaker)=speakers.get(ssrc)else{return true;};
                    if speaker==self.bot{return false;}
                    if session.consent(self.route,speaker)==VoiceConsent::None{return true;}
                    data.decoded_voice.as_ref().is_none_or(|pcm|audible_group_pcm(pcm))
                }){session.social.activity(self.route,Instant::now());}
                if session.route == Some(self.route) && !tick.speaking.is_empty() {
                    session.refresh_social(Instant::now());
                }
                for (ssrc, data) in &tick.speaking {
                    let Some(&speaker) = speakers.get(ssrc) else {
                        if data.packet.is_some() {
                            self.counters.unknown_speakers.fetch_add(1,Ordering::Relaxed);
                        }
                        continue;
                    };
                    let Some(entry) = session.entries.get(&speaker) else {
                        continue;
                    };
                    if session.route != Some(self.route)
                        || entry.allowed == VoiceConsent::None
                        || entry.capture_after > Instant::now()
                        || !account_in_channel(&self.cache, self.route.channel, speaker)
                    {
                        continue;
                    }
                    if data.packet.is_none(){continue;} // packet-loss concealment is not new speech
                    self.counters.eligible_packets.fetch_add(1,Ordering::Relaxed);
                    if let Some(pcm) = data.decoded_voice.as_ref().filter(|pcm| !pcm.is_empty()) {
                        self.counters.decoded_packets.fetch_add(1,Ordering::Relaxed);
                        let stamp = entry.stamp;
                        let sent = self.frames.try_send(VoiceFrame {
                            source: self.route.channel,
                            speaker,
                            pcm: pcm.clone(),
                            captured_at:Instant::now(),
                            route: self.route,
                            sessions: Arc::clone(&self.sessions),
                            stamp,
                            solo_epoch: session.social.solo_epoch(self.route,speaker),
                            group_epoch: session.social.group_epoch(self.route,speaker),
                        }).is_ok();
                        if sent { self.counters.queued_frames.fetch_add(1,Ordering::Relaxed); }
                        else { self.counters.dropped_frames.fetch_add(1,Ordering::Relaxed); }
                    }
                }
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

pub(crate) struct VoiceRuntime {
    owner: Snowflake,
    channels: BTreeSet<Channel>,
    discovered: bool,
    contact_ops:AsyncMutex<()>,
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
            songbird::Config::default().decode_mode(DecodeMode::Decode(Default::default())),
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
            active_reply:None,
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
    /// A private portable-memory revoke also drops any cached public marker
    /// before the asynchronous store operation. The store revokes atomically.
    pub(crate) async fn contact_revocation_guard(&self,account:Snowflake)->tokio::sync::MutexGuard<'_,()>{
        // Serialize private portable consent revocation with asynchronous
        // voice familiarity reads. Keep this until the private DB request
        // returns, so a concurrent consent cannot reload a stale marker.
        let guard=self.contact_ops.lock().await;
        if let Ok(mut session)=self.sessions.lock(){session.revoke_contact_cache(account);}
        guard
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
    async fn familiarity(&self,ctx:&Context,guild:GuildId,channel:ChannelId,account:Snowflake,enable:bool)->&'static str{
        let prepared={
            let Ok(mut session)=self.sessions.lock() else{return "Familiarity is unavailable."};
            let Some(identity)=ContactIdentity::new(account,guild.get(),channel.get()) else{return "Familiarity is unavailable."};
            let Some(store)=session.contact_store.clone() else{
                if !enable {session.revoke_contact_cache(account);}
                return "Durable familiarity is unavailable; recognition only lasts while this host runs.";
            };
            if enable{
                let Some(route)=session.route.filter(|r|r.channel.guild==guild.get()) else{return "Join Soulbot's voice room and opt in to live speech first."};
                if !account_in_channel(&ctx.cache,route.channel,account)||session.consent(route,account)==VoiceConsent::None{
                    return "Join Soulbot's voice room and opt in to live speech first.";
                }
            }else{session.revoke_contact_cache(account);}
            (identity,store)
        };
        let (identity,store)=prepared;
        let result=store.set_contact_enabled(identity,enable).await;
        if enable{
            if result.is_some_and(|m|m.enabled){
                // Reload rather than trusting a stale enable result. The
                // portable consent may have been revoked concurrently.
                self.load_familiarity(account).await;
                "Durable familiarity enabled. Only the fact that you have directly conversed is remembered; no notes are spoken."
            }else{"Enable portable personal /memory first, then try /voice-familiarity remember again."}
        }else if result.is_some(){"Durable familiarity forgotten. Private Memory notes are unchanged."}
        else{"Current-session familiarity forgotten; durable storage could not be verified."}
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
            CreateCommand::new("voice-familiarity")
                .description("Choose whether this character may recognize you in future calls")
                .add_option(CreateCommandOption::new(CommandOptionType::String,"mode","Optional first-contact marker only; needs portable personal Memory")
                    .required(true).add_string_choice("Remember prior direct conversations","remember").add_string_choice("Forget familiarity","forget")),
            CreateCommand::new("voice-consent")
                .description("Choose how Soulbot may use your speech now and in future calls here")
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::String,
                        "mode",
                        "Your own permission in this server; off revokes it at any time",
                    )
                    .required(true)
                    .add_string_choice("Off — revoke current and future permission", "off")
                    .add_string_choice("Allow live transcription, including future calls", "live")
                    .add_string_choice("Allow live and local archive, including future calls", "archive"),
                ),
        ]
    }

    pub(crate) fn matches(name: &str) -> bool {
        matches!(name, "join" | "leave" | "follow" | "voice-consent" | "voice-familiarity")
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
        let mode = (name == "voice-consent").then(|| command.data.options.iter()
            .find(|item| item.name == "mode")
            .and_then(|item| match &item.value {
                CommandDataOptionValue::String(value) => parse_consent(value),
                _ => None,
            })).flatten();
        // Clear current frames, generation, playback and durable grant before Discord HTTP.
        let revoked = (mode == Some(VoiceConsent::None))
            .then(|| self.revoke_voice(guild, bot_id, requester));
        // A grant pending on Discord HTTP must not override a newer revoke or room change.
        let requested = self.sessions.lock().ok().and_then(|session|
            session.route.map(|route| (route,session.consent_revisions.get(&requester).copied().unwrap_or(0))));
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
        let status = if name == "voice-consent" {
            let _contact=self.contact_ops.lock().await;
            let status = revoked.unwrap_or_else(|| self.consent(ctx,guild,bot_id,requester,mode,requested));
            if mode.is_some_and(|value|value!=VoiceConsent::None)&&self.sessions.lock().is_ok_and(|s|
                s.route.is_some_and(|r|r.channel.guild==guild.get()&&s.consent(r,requester)!=VoiceConsent::None)){
                self.load_familiarity(requester).await;
            }
            status
        } else if name=="voice-familiarity"{
            let _contact=self.contact_ops.lock().await;
            let enabled=command.data.options.iter().find(|item|item.name=="mode").and_then(|item|match &item.value{
                CommandDataOptionValue::String(value) if value=="remember"=>Some(true),
                CommandDataOptionValue::String(value) if value=="forget"=>Some(false),_=>None,
            });
            match enabled{Some(enabled)=>self.familiarity(ctx,guild,command.channel_id,requester,enabled).await,None=>"Choose remember or forget."}
        } else if requester != self.owner || bot_id == 0 {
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
                            "Joined the voice channel. Use /voice-consent to choose or revoke how Soulbot may use your speech."
                        }
                    } else {
                        "Couldn't join. Be in an available voice channel and check the bot's View, Connect, Speak and Send Messages permissions."
                    }
                }
                _ => return,
            }
        };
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
            if voice_consent::revoke(path,key).is_err() {
                // Refuse to load any persisted grants until this host is restarted.
                session.persistent_reads_disabled = true;
                return "Your live permission is off, but the saved permission could not be removed from local storage. Ask the host to repair storage and remove it before restarting.";
            }
        }
        "Transcription is off for you now and in future calls in this server. Existing archives and durable familiarity are not erased."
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
            (VoiceConsent::LiveOnly, true) => "Live transcription allowed now and in future calls in this server. No local transcript archive. Use /voice-consent off to revoke.",
            (VoiceConsent::LiveAndArchive, true) => "Live transcription and local archiving permitted now and in future calls in this server. Use /voice-consent off to revoke.",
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
            "Soulbot is joining. Only speakers who explicitly opted in can be transcribed. Your saved /voice-consent choice for this bot and server can resume after this notice (live only or live plus local transcript archive). Use /voice-consent to choose and /voice-consent off at any time to revoke. Leaving stops capture; it does not remove a saved choice. In a small quiet room, after everyone opts in, Soulbot may briefly introduce itself or greet a consenting acquaintance. It keeps a session-only contact marker, not private memories. Optional future recognition requires portable personal /memory and /voice-familiarity remember. Use /voice-familiarity forget to erase recognition, or opt out of live speech to stop greetings.",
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
            counters: Arc::clone(&self.counters),
            driver_valid: AtomicBool::new(true),
        });
        for event in [
            CoreEvent::SpeakingStateUpdate,
            CoreEvent::ClientDisconnect,
            CoreEvent::VoiceTick,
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
            let restored=self.restore_voice(ctx,route,bot,initial_members,None);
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
                    session.invalidate_room_scope(route);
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
                voice_consent::load(path,key).ok().flatten()?;
                if !session.set_consent(route,user,VoiceConsent::None) { return None; }
                Some((route,session.stamp))
            });
            if let Some((route,stamp)) = pending {
                let notice = CreateMessage::new().content(
                    "Soulbot voice is active. Only explicitly opted-in speakers may be transcribed. A saved choice after rejoining may allow live transcription or also a local archive. Use /voice-consent off at any time to revoke.",
                );
                if ChannelId::new(route.channel.channel).send_message(&ctx.http,notice).await.is_ok() {
                    let restored=self.restore_voice(ctx,route,bot,[user],Some((user,stamp)));
                    let _contact=self.contact_ops.lock().await;
                    for account in restored {self.load_familiarity(account).await;}
                }
            }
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
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn loaded_durable_contact_requires_current_consent_and_revoke_invalidates_greeting(){
        let mut policy=DiscordPolicy::new(0,1,[10],[CHANNEL]);
        let route=policy.join_voice(CHANNEL,1,true,true).unwrap();
        let mut session=Session{owner:1,policy,route:Some(route),entries:BTreeMap::new(),stamp:0,closing:false,
            social:SocialState::default(),room_cache:None,room_http:None,contact_store:None,contact_revisions:BTreeMap::new(),contact_epoch:0,voice_consent_store:None,persistent_reads_disabled:false,active_reply:None,active_greeting:None,consent_revisions:BTreeMap::new()};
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
            active_reply:None,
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
        assert_eq!(voice_consent::load(&root,key).unwrap(),None);
        assert_eq!(voice_consent::load(&root,other).unwrap().unwrap().scope,VoiceConsent::LiveOnly);
        runtime.sessions.lock().unwrap().disconnect(route);
        assert!(runtime.revoke_voice(GuildId::new(10),5,4).contains("off for you now"));
        assert_eq!(voice_consent::load(&root,other).unwrap(),None);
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
        active_reply:None,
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
