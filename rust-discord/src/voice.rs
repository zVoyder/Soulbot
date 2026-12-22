//! Voice transport for a self-hosted application account. Songbird owns all
//! Discord voice signaling, packet handling, codecs and encryption.

use crate::social::{GreetingTicket,SocialState};
use serenity::all::{
    Cache, ChannelId, ChannelType, CommandDataOptionValue, CommandInteraction, CommandOptionType,
    Context, CreateCommand, CreateCommandOption, CreateInteractionResponse,
    CreateInteractionResponseMessage, CreateMessage, EditInteractionResponse, GuildId, Permissions,
    UserId, VoiceState,
};
use serenity::async_trait;
use songbird::driver::DecodeMode;
use songbird::{CoreEvent, Event, EventContext, EventHandler, Songbird};
use soulbot_core::discord::{Channel, DiscordPolicy, Snowflake, VoiceConsent, VoiceRoute};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, Mutex as AsyncMutex};

const FRAME_QUEUE: usize = 100;
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

pub struct VoiceConfig {
    pub channels: BTreeSet<Channel>,
}

/// A bounded queue of attributed decoded frames; the gateway never writes raw
/// audio to disk. Clients must re-check consent before using a queued frame
/// and again before committing a transcript.
pub struct VoiceFrame {
    pub source: Channel,
    pub speaker: Snowflake,
    pub pcm: Vec<i16>,
    route: VoiceRoute,
    sessions: Arc<Mutex<Session>>,
    stamp: u64,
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
    policy: DiscordPolicy,
    route: Option<VoiceRoute>,
    entries: BTreeMap<Snowflake, ConsentEntry>,
    stamp: u64,
    closing: bool,
    social: SocialState,
    room_cache: Option<(Arc<Cache>,Snowflake)>,
}

impl Session {
    fn consent(&self, route: VoiceRoute, user: Snowflake) -> VoiceConsent {
        if self.route == Some(route) {
            self.policy.voice_consent(route, user)
        } else {
            VoiceConsent::None
        }
    }

    fn set_consent(&mut self, route: VoiceRoute, user: Snowflake, consent: VoiceConsent) -> bool {
        let Some(stamp) = self.stamp.checked_add(1) else {
            return false;
        };
        if self.policy.set_consent(route, user, consent).is_err() {
            return false;
        }
        self.stamp = stamp;
        if consent == VoiceConsent::None {
            self.entries.remove(&user);
        } else {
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

    fn disconnect(&mut self, route: VoiceRoute) {
        if self.policy.gateway_disconnected(route).is_ok() {
            self.route = None;
            self.entries.clear();
            self.room_cache=None;
            self.social.clear_room();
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
}

#[derive(Clone)]
pub(crate) struct GreetingAuthorization {
    pub ticket:GreetingTicket,
    stamps:BTreeMap<Snowflake,u64>,
}
impl GreetingAuthorization {
    pub(crate) fn speaker(&self)->Snowflake{self.ticket.members.iter().next().copied().unwrap_or(0)}
}

/// An opaque handle for sending audio to the same current route. It rejects
/// turn output when the target session expired or moved.
impl VoiceEndpoint {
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
    pub(crate) fn reciprocal_allowed(&self,route:VoiceRoute,account:Snowflake)->bool{
        let Ok(mut session)=self.sessions.lock() else{return false};
        if session.closing||session.route!=Some(route)||session.consent(route,account)==VoiceConsent::None{return false;}
        session.refresh_social(Instant::now());
        session.social.single_member(route,account)
    }
    pub(crate) fn remember_contact(&self,frame:&VoiceFrame){
        if let Ok(mut session)=self.sessions.lock(){
            if session.route==Some(frame.route)&&session.entries.get(&frame.speaker).is_some_and(|entry|entry.stamp==frame.stamp)
                &&session.consent(frame.route,frame.speaker)!=VoiceConsent::None{
                session.social.mark_known(frame.speaker,Instant::now());
            }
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
                    session.set_consent(self.route, user, VoiceConsent::None);
                }
            }
            EventContext::VoiceTick(tick) => {
                if !account_in_channel(&self.cache, self.route.channel, self.bot)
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
                // Quiet-room gating needs only the speaking packet metadata.
                // Unknown speakers also count as activity; never examine
                // their unconsented PCM.
                if tick.speaking.keys().any(|ssrc|speakers.get(ssrc).is_none_or(|id|*id!=self.bot)){
                    session.social.activity(self.route,Instant::now());
                }
                for (ssrc, data) in &tick.speaking {
                    let Some(&speaker) = speakers.get(ssrc) else {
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
                    if let Some(pcm) = data.decoded_voice.as_ref().filter(|pcm| !pcm.is_empty()) {
                        let stamp = entry.stamp;
                        let _ = self.frames.try_send(VoiceFrame {
                            source: self.route.channel,
                            speaker,
                            pcm: pcm.clone(),
                            route: self.route,
                            sessions: Arc::clone(&self.sessions),
                            stamp,
                        });
                    }
                }
            }
            EventContext::DriverDisconnect(_) | EventContext::DriverReconnect(_) => {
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
    ctrl: Arc<AsyncMutex<Control>>,
    sessions: Arc<Mutex<Session>>,
    manager: Arc<Songbird>,
    frames: mpsc::Sender<VoiceFrame>,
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
            room_cache:None,
        }));
        let ctrl = Arc::new(AsyncMutex::new(Control::default()));
        let endpoint = VoiceEndpoint {
            manager: Arc::clone(&manager),
            sessions: Arc::clone(&sessions),
            ctrl: Arc::clone(&ctrl),
        };
        (
            Self {
                owner,
                channels: config.channels,
                discovered,
                sessions,
                frames,
                manager,
                ctrl,
            },
            endpoint,
            receive,
        )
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
            CreateCommand::new("voice-consent")
                .description("Choose how Soulbot may use your speech in this call")
                .add_option(
                    CreateCommandOption::new(
                        CommandOptionType::String,
                        "mode",
                        "Apply to this call only",
                    )
                    .required(true)
                    .add_string_choice("No transcription", "off")
                    .add_string_choice("Live transcription only", "live")
                    .add_string_choice("Live and local transcript archive", "archive"),
                ),
        ]
    }

    pub(crate) fn matches(name: &str) -> bool {
        matches!(name, "join" | "leave" | "follow" | "voice-consent")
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
        let requester = command.user.id.get();
        let name = command.data.name.as_str();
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
            let mode = command
                .data
                .options
                .iter()
                .find(|item| item.name == "mode")
                .and_then(|item| match &item.value {
                    CommandDataOptionValue::String(value) => parse_consent(value),
                    _ => None,
                });
            self.consent(ctx, guild, requester, mode)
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
                            "Following the host in permitted channels in this server. Each speaker must opt in with /voice-consent after a move."
                        } else {
                            "Joined the voice channel. Each speaker can opt in with /voice-consent."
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

    fn consent(
        &self,
        ctx: &Context,
        guild: GuildId,
        requester: Snowflake,
        mode: Option<VoiceConsent>,
    ) -> &'static str {
        let (Ok(mut session), Some(mode)) = (self.sessions.lock(), mode) else {
            return "Consent could not be updated.";
        };
        let Some(route) = session.route else {
            return "Soulbot isn't in an active voice call.";
        };
        if route.channel.guild != guild.get()
            || !account_in_channel(&ctx.cache, route.channel, requester)
        {
            return "Join Soulbot's voice channel before setting your speech preference.";
        }
        if !session.set_consent(route, requester, mode) {
            return "Consent could not be updated.";
        }
        if mode==VoiceConsent::None {session.social.forget(requester);}
        match mode {
            VoiceConsent::None => "Future transcription is off for you in this call. Session contact recognition forgotten.",
            VoiceConsent::LiveOnly => {
                "Live transcription is on for you. Future transcripts will not be archived."
            }
            VoiceConsent::LiveAndArchive => {
                "Live transcription and local archival of your future transcripts are allowed."
            }
        }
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
        // Notify the room before joining. If an announcement cannot be posted,
        // refuse to start a potentially surprising capture session.
        if room.send_message(&ctx.http, CreateMessage::new().content(
            "Soulbot is joining. By default it does not transcribe anyone. Use /voice-consent to opt in to live transcription, optionally allow a local transcript archive, or turn transcription back off. Preferences expire when you leave or when the call changes. In a small quiet room, after everyone opts in, Soulbot may briefly introduce itself or greet a consenting acquaintance. It keeps a session-only contact marker, not private memories; choose off to forget it.",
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
        let Ok(call) = self.manager.join(guild, target).await else {
            self.leave(ctrl).await;
            return false;
        };
        if self.permitted_route(ctx, guild, bot) != Some(channel) {
            self.leave(ctrl).await;
            return false;
        }
        let mut call = call.lock().await;
        let capture = Arc::new(FrameCapture {
            route,
            sessions: Arc::clone(&self.sessions),
            cache: Arc::clone(&ctx.cache),
            bot,
            frames: self.frames.clone(),
            speakers: Mutex::default(),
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
        let activated = self.sessions.lock().is_ok_and(|mut session| {
            if session.closing { return false; }
            session.route = Some(route);
            session.room_cache=Some((Arc::clone(&ctx.cache),bot));
            session.refresh_social(Instant::now());
            true
        });
        drop(call);
        if !activated { self.leave(ctrl).await; }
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
            if self.manager.remove(guild).await.is_err() {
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
                if new.channel_id != Some(ChannelId::new(route.channel.channel)) {
                    if user == bot || user == self.owner {
                        session.disconnect(route);
                    } else {
                        session.set_consent(route, user, VoiceConsent::None);
                    }
                }
            }
        }
        if user != self.owner && user != bot {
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
    fn old_pcm_cannot_become_eligible_after_reconsenting() {
        let mut policy = DiscordPolicy::new(0, 1, [10], [CHANNEL]);
        let route = policy.join_voice(CHANNEL, 1, true, true).unwrap();
        let sessions = Arc::new(Mutex::new(Session {
            policy,
            route: Some(route),
            entries: BTreeMap::new(),
            stamp: 0,
            closing: false,
            social:SocialState::default(),
            room_cache:None,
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
            route,
            sessions: sessions.clone(),
            stamp,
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
    fn consent_is_explicit_and_unrecognized_values_do_not_opt_in() {
        assert_eq!(parse_consent("off"), Some(VoiceConsent::None));
        assert_eq!(parse_consent("live"), Some(VoiceConsent::LiveOnly));
        assert_eq!(parse_consent("archive"), Some(VoiceConsent::LiveAndArchive));
        assert_eq!(parse_consent("yes"), None);
    }
}

#[cfg(test)]
pub(crate) fn test_frame() -> (Arc<VoiceFrame>, impl Fn()) {
    let source = Channel {
        guild: 10,
        channel: 100,
    };
    let speaker = 2;
    let mut policy = DiscordPolicy::new(0, 1, [10], [source]);
    let route = policy.join_voice(source, 1, true, true).unwrap();
    let mut state = Session {
        policy,
        route: Some(route),
        entries: BTreeMap::new(),
        stamp: 0,
        closing: false,
        social:SocialState::default(),
        room_cache:None,
    };
    assert!(state.set_consent(route, speaker, VoiceConsent::LiveOnly));
    let stamp = state.stamp;
    let sessions = Arc::new(Mutex::new(state));
    let frame = Arc::new(VoiceFrame {
        source,
        speaker,
        pcm: vec![],
        route,
        sessions: sessions.clone(),
        stamp,
    });
    let disconnect = move || sessions.lock().unwrap().disconnect(route);
    (frame, disconnect)
}
