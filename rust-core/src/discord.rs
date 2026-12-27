//! Transport-independent Discord policy. The gateway must supply authenticated
//! event identities, resolve live permissions, and execute only approved actions.

use std::collections::{BTreeMap, BTreeSet};

pub type Snowflake = u64;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Channel {
    pub guild: Snowflake,
    pub channel: Snowflake,
}

/// Only construct these from trusted gateway fields, never model output.
pub struct TextEvent<'a> {
    pub source: Channel,
    pub author: Snowflake,
    pub message: Snowflake,
    pub author_is_bot: bool,
    pub webhook: bool,
    pub mentions: &'a [Snowflake],
    pub content: &'a str,
    pub can_reply: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ask {
    pub source: Channel,
    pub author: Snowflake,
    pub prompt: String,
    /// Present for a normal message reply, not an interaction response.
    pub reply_to: Option<Snowflake>,
}

/// Live channel permissions evaluated by the official Discord adapter for the
/// requesting account and for the bot, including applicable thread overrides.
pub struct Destination<'a> {
    pub channel: Channel,
    pub name: &'a str,
    pub owner_can_view_and_send: bool,
    pub bot_can_view_and_send: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub struct SendText {
    pub destination: Channel,
    pub content: String,
    /// The transport must explicitly send an empty Discord allowed_mentions
    /// parse list, with no user/role lists and replied_user=false.
    pub suppress_all_mentions: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    DisabledGuild,
    NotOwner,
    MissingPermission,
    UnapprovedVoiceChannel,
    VoiceRouteBusy,
    StaleVoiceRoute,
    DestinationUnavailable,
    DestinationAmbiguous,
    InvalidContent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VoiceRoute {
    pub channel: Channel,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum VoiceConsent {
    #[default]
    None,
    LiveOnly,
    LiveAndArchive,
    /// Explicit new grant: local conversation and configured cloud text.
    All,
}

pub struct DiscordPolicy {
    bot: Snowflake,
    owner: Snowflake,
    guilds: BTreeSet<Snowflake>,
    voice_channels: BTreeSet<Channel>,
    voice_route: Option<VoiceRoute>,
    generation: u64,
    consent: BTreeMap<Snowflake, VoiceConsent>,
}

impl DiscordPolicy {
    /// An empty guild/channel list denies access. Bot tokens never enter policy.
    pub fn new(
        bot: Snowflake,
        owner: Snowflake,
        guilds: impl IntoIterator<Item = Snowflake>,
        voice_channels: impl IntoIterator<Item = Channel>,
    ) -> Self {
        Self {
            bot,
            owner,
            guilds: guilds.into_iter().collect(),
            voice_channels: voice_channels.into_iter().collect(),
            voice_route: None,
            generation: 0,
            consent: BTreeMap::new(),
        }
    }

    pub fn on_mention(&self, event: TextEvent<'_>) -> Option<Ask> {
        if event.author_is_bot
            || event.author == self.bot
            || event.webhook
            || !event.mentions.contains(&self.bot)
        {
            return None;
        }
        let prompt = event
            .content
            .replace(&format!("<@{}>", self.bot), "")
            .replace(&format!("<@!{}>", self.bot), "");
        self.ask(event.source, event.author, &prompt, event.can_reply)
            .ok()
            .map(|mut ask| {
                ask.reply_to = Some(event.message);
                ask
            })
    }

    pub fn ask(
        &self,
        source: Channel,
        author: Snowflake,
        prompt: &str,
        can_reply: bool,
    ) -> Result<Ask, Denial> {
        self.check_guild(source)?;
        if !can_reply {
            return Err(Denial::MissingPermission);
        }
        if prompt.trim().is_empty() {
            return Err(Denial::InvalidContent);
        }
        Ok(Ask {
            source,
            author,
            prompt: prompt.trim().to_owned(),
            reply_to: None,
        })
    }

    /// The UI/gateway must first establish explicit user intent to send this
    /// content. A mention, transcript, or model suggestion alone is not consent.
    pub fn owner_send(
        &self,
        source: Channel,
        author: Snowflake,
        requested_name: &str,
        content: &str,
        destinations: &[Destination<'_>],
    ) -> Result<SendText, Denial> {
        self.require_owner(source, author)?;
        let name = requested_name.trim().trim_start_matches('#');
        if name.is_empty() || content.trim().is_empty() || content.encode_utf16().count() > 2000 {
            return Err(Denial::InvalidContent);
        }
        let matching: BTreeSet<_> = destinations
            .iter()
            .filter(|candidate| {
                candidate.channel.guild == source.guild
                    && candidate.owner_can_view_and_send
                    && candidate.bot_can_view_and_send
                    && candidate.name.eq_ignore_ascii_case(name)
            })
            .map(|candidate| candidate.channel)
            .collect();
        match matching.len() {
            0 => Err(Denial::DestinationUnavailable),
            1 => Ok(SendText {
                destination: *matching.first().unwrap(),
                content: content.to_owned(),
                suppress_all_mentions: true,
            }),
            _ => Err(Denial::DestinationAmbiguous),
        }
    }

    /// Text remains live across guilds. Voice has at most one active route.
    /// A follow/move requires an explicit leave of the old route before join.
    /// Called by the authenticated Discord adapter only after discovering a
    /// live, permitted voice channel and successfully notifying its members.
    /// Preserve route generations and never replace a connection in place.
    pub fn set_discovered_voice_target(&mut self, channel: Channel) -> Result<(), Denial> {
        if self.voice_route.is_some() {
            return Err(Denial::VoiceRouteBusy);
        }
        if self.owner == 0 || channel.guild == 0 || channel.channel == 0 {
            return Err(Denial::MissingPermission);
        }
        self.guilds = [channel.guild].into_iter().collect();
        self.voice_channels = [channel].into_iter().collect();
        Ok(())
    }

    pub fn join_voice(
        &mut self,
        channel: Channel,
        author: Snowflake,
        authorized_member_channel: bool,
        bot_can_connect_and_speak: bool,
    ) -> Result<VoiceRoute, Denial> {
        self.require_owner(channel, author)?;
        if !self.voice_channels.contains(&channel) {
            return Err(Denial::UnapprovedVoiceChannel);
        }
        if !authorized_member_channel || !bot_can_connect_and_speak {
            return Err(Denial::MissingPermission);
        }
        if let Some(active) = self.voice_route {
            return if active.channel == channel {
                Ok(active)
            } else {
                Err(Denial::VoiceRouteBusy)
            };
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(Denial::VoiceRouteBusy)?;
        let route = VoiceRoute {
            channel,
            generation: self.generation,
        };
        self.voice_route = Some(route);
        Ok(route)
    }

    pub fn leave_voice(&mut self, route: VoiceRoute, author: Snowflake) -> Result<(), Denial> {
        self.require_owner(route.channel, author)?;
        self.gateway_disconnected(route)
    }

    /// Also call on unexpected voice transport loss. A stale event cannot clear
    /// a replacement connection or modify its speaker permissions.
    pub fn gateway_disconnected(&mut self, route: VoiceRoute) -> Result<(), Denial> {
        self.check_route(route)?;
        self.voice_route = None;
        self.consent.clear();
        Ok(())
    }

    /// Invoke only on explicit consent from this authenticated speaker in the
    /// current voice session. Default is no transcription and no archive.
    pub fn set_consent(
        &mut self,
        route: VoiceRoute,
        speaker: Snowflake,
        consent: VoiceConsent,
    ) -> Result<(), Denial> {
        self.check_route(route)?;
        if consent == VoiceConsent::None {
            self.consent.remove(&speaker);
        } else {
            self.consent.insert(speaker, consent);
        }
        Ok(())
    }

    pub fn voice_consent(&self, route: VoiceRoute, speaker: Snowflake) -> VoiceConsent {
        if self.check_route(route).is_ok() {
            self.consent.get(&speaker).copied().unwrap_or_default()
        } else {
            VoiceConsent::None
        }
    }

    fn check_guild(&self, channel: Channel) -> Result<(), Denial> {
        if channel.guild == 0 || !self.guilds.contains(&channel.guild) {
            return Err(Denial::DisabledGuild);
        }
        if channel.channel == 0 {
            return Err(Denial::MissingPermission);
        }
        Ok(())
    }

    fn require_owner(&self, channel: Channel, author: Snowflake) -> Result<(), Denial> {
        self.check_guild(channel)?;
        if self.owner == 0 || author != self.owner {
            return Err(Denial::NotOwner);
        }
        Ok(())
    }

    fn check_route(&self, route: VoiceRoute) -> Result<(), Denial> {
        if self.voice_route == Some(route) {
            Ok(())
        } else {
            Err(Denial::StaleVoiceRoute)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Channel = Channel {
        guild: 10,
        channel: 100,
    };
    const B: Channel = Channel {
        guild: 20,
        channel: 200,
    };
    const C: Channel = Channel {
        guild: 30,
        channel: 300,
    };
    const OWNER: Snowflake = 1;
    const BOT: Snowflake = 2;
    const GUEST: Snowflake = 3;

    fn policy() -> DiscordPolicy {
        DiscordPolicy::new(BOT, OWNER, [A.guild, B.guild], [A, B])
    }
    fn mention(source: Channel) -> TextEvent<'static> {
        TextEvent {
            source,
            author: GUEST,
            message: 1000,
            author_is_bot: false,
            webhook: false,
            mentions: &[BOT],
            content: "<@2> hello <@22>",
            can_reply: true,
        }
    }
    fn target(channel: Channel) -> Destination<'static> {
        Destination {
            channel,
            name: "announcements",
            owner_can_view_and_send: true,
            bot_can_view_and_send: true,
        }
    }
    #[test]
    fn mentions_in_both_installed_guilds_reply_only_to_origin() {
        let p = policy();
        for channel in [A, B] {
            let reply = p.on_mention(mention(channel)).unwrap();
            assert_eq!(reply.source, channel);
            assert_eq!(reply.reply_to, Some(1000));
            assert_eq!(reply.prompt, "hello <@22>");
            assert_eq!(reply.author, GUEST);
        }
        assert!(p.on_mention(mention(C)).is_none());
    }
    #[test]
    fn mention_metadata_and_send_permission_are_required() {
        let p = policy();
        for event in [
            TextEvent {
                mentions: &[22],
                ..mention(A)
            },
            TextEvent {
                author_is_bot: true,
                ..mention(A)
            },
            TextEvent {
                webhook: true,
                ..mention(A)
            },
            TextEvent {
                can_reply: false,
                ..mention(A)
            },
            TextEvent {
                author: BOT,
                ..mention(A)
            },
        ] {
            assert!(p.on_mention(event).is_none());
        }
    }
    #[test]
    fn slash_ask_does_not_depend_on_bot_mention() {
        let p = policy();
        assert_eq!(p.ask(B, GUEST, " hello ", true).unwrap().prompt, "hello");
        assert_eq!(p.ask(A, GUEST, "   ", true), Err(Denial::InvalidContent));
        assert_eq!(
            p.ask(Channel { guild: 0, ..A }, GUEST, "hi", true),
            Err(Denial::DisabledGuild)
        );
    }
    #[test]
    fn owner_send_cannot_cross_guilds_and_mutes_mentions() {
        let p = policy();
        assert_eq!(
            p.owner_send(A, GUEST, "announcements", "hey", &[target(A)]),
            Err(Denial::NotOwner)
        );
        assert_eq!(
            p.owner_send(A, OWNER, "announcements", "hey", &[target(B)]),
            Err(Denial::DestinationUnavailable)
        );
        let send = p
            .owner_send(
                A,
                OWNER,
                "#Announcements",
                "hey @everyone",
                &[target(A), target(B)],
            )
            .unwrap();
        assert_eq!(send.destination, A);
        assert!(send.suppress_all_mentions);
    }
    #[test]
    fn hidden_targets_do_not_leak_and_ambiguity_fails_closed() {
        let p = policy();
        let other = Channel { channel: 101, ..A };
        assert_eq!(
            p.owner_send(
                A,
                OWNER,
                "announcements",
                "hey",
                &[
                    Destination {
                        bot_can_view_and_send: false,
                        ..target(A)
                    },
                    Destination {
                        owner_can_view_and_send: false,
                        ..target(other)
                    },
                ]
            ),
            Err(Denial::DestinationUnavailable)
        );
        assert_eq!(
            p.owner_send(
                A,
                OWNER,
                "announcements",
                "hey",
                &[target(A), target(other)]
            ),
            Err(Denial::DestinationAmbiguous)
        );
    }
    #[test]
    fn discovered_routes_require_owner_live_permission_and_fresh_consent() {
        let mut p = DiscordPolicy::new(BOT, OWNER, [], []);
        assert_eq!(p.join_voice(A, OWNER, true, true), Err(Denial::DisabledGuild));
        p.set_discovered_voice_target(A).unwrap();
        assert_eq!(p.join_voice(A, GUEST, true, true), Err(Denial::NotOwner));
        assert_eq!(p.join_voice(A, OWNER, true, false), Err(Denial::MissingPermission));
        let old = p.join_voice(A, OWNER, true, true).unwrap();
        p.set_consent(old, GUEST, VoiceConsent::LiveAndArchive).unwrap();
        assert_eq!(p.set_discovered_voice_target(B), Err(Denial::VoiceRouteBusy));
        p.gateway_disconnected(old).unwrap();
        p.set_discovered_voice_target(B).unwrap();
        let new = p.join_voice(B, OWNER, true, true).unwrap();
        assert_ne!(old, new);
        assert_eq!(p.voice_consent(old, GUEST), VoiceConsent::None);
        assert_eq!(p.voice_consent(new, GUEST), VoiceConsent::None);
        assert_eq!(p.set_discovered_voice_target(A), Err(Denial::VoiceRouteBusy));
    }
    #[test]
    fn voice_uses_a_single_consented_route_but_text_stays_active() {
        let mut p = policy();
        let unapproved = Channel { channel: 101, ..A };
        assert_eq!(
            p.join_voice(unapproved, OWNER, true, true),
            Err(Denial::UnapprovedVoiceChannel)
        );
        assert_eq!(p.join_voice(A, GUEST, true, true), Err(Denial::NotOwner));
        assert_eq!(
            p.join_voice(A, OWNER, false, true),
            Err(Denial::MissingPermission)
        );
        let first = p.join_voice(A, OWNER, true, true).unwrap();
        assert_eq!(
            p.join_voice(B, OWNER, true, true),
            Err(Denial::VoiceRouteBusy)
        );
        assert!(p.on_mention(mention(B)).is_some());
        assert_eq!(p.voice_consent(first, GUEST), VoiceConsent::None);
        p.set_consent(first, GUEST, VoiceConsent::LiveOnly).unwrap();
        assert_eq!(p.voice_consent(first, GUEST), VoiceConsent::LiveOnly);
        assert_eq!(p.voice_consent(first, OWNER), VoiceConsent::None);
        p.set_consent(first, GUEST, VoiceConsent::LiveAndArchive)
            .unwrap();
        assert_eq!(p.voice_consent(first, GUEST), VoiceConsent::LiveAndArchive);
        p.leave_voice(first, OWNER).unwrap();
        let second = p.join_voice(A, OWNER, true, true).unwrap();
        assert_ne!(first, second);
        assert_eq!(p.voice_consent(second, GUEST), VoiceConsent::None);
        assert_eq!(p.gateway_disconnected(first), Err(Denial::StaleVoiceRoute));
        assert_eq!(
            p.set_consent(first, GUEST, VoiceConsent::LiveAndArchive),
            Err(Denial::StaleVoiceRoute)
        );
        p.set_consent(second, GUEST, VoiceConsent::LiveOnly)
            .unwrap();
        p.set_consent(second, GUEST, VoiceConsent::None).unwrap();
        assert_eq!(p.voice_consent(second, GUEST), VoiceConsent::None);
    }
}
