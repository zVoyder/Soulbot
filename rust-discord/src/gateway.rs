#[cfg(feature = "voice")]
use crate::voice::{VoiceConfig, VoiceEndpoint, VoiceFrame, VoiceRuntime};
use serenity::all::{
    CommandDataOptionValue, CommandOptionType, Context, CreateAllowedMentions, CreateCommand,
    CreateCommandOption, CreateInteractionResponse, CreateInteractionResponseMessage,
    CreateMessage, EditInteractionResponse, EventHandler, GatewayIntents, GuildId, Interaction,
    Message, Ready,
};
use serenity::{async_trait, Client};
#[cfg(feature = "voice")]
use songbird::SerenityInit;
use soulbot_core::discord::{Ask, Channel, DiscordPolicy, Snowflake, TextEvent};
use std::collections::BTreeSet;
use std::env;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

const RESPONSE_BUDGET: Duration = Duration::from_secs(60);
const MAX_CONTENT_UNITS: usize = 2000;

#[async_trait]
pub trait ReplyEngine: Send + Sync + 'static {
    /// Return user-facing text only. Keep tool actions out of this callback.
    /// Key conversation history by source guild/channel, not by author alone.
    async fn respond(&self, ask: Ask) -> Option<String>;
}

pub struct GatewayConfig {
    pub owner: Snowflake,
    pub guilds: BTreeSet<Snowflake>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartupError {
    EmptyConfiguration,
    MissingToken,
    ClientInitializationFailed,
}

struct Handler {
    config: GatewayConfig,
    engine: Arc<dyn ReplyEngine>,
    capacity: Semaphore,
    bot_id: AtomicU64,
    memory: Option<Arc<dyn crate::memory::MemoryGateway>>,
    #[cfg(feature = "voice")]
    voice: Option<VoiceRuntime>,
}

/// Construct a Serenity client for the explicit guild allowlist. The host owns
/// startup/shutdown through Serenity's lifecycle. Without a configured token,
/// no connection is made. Do not log the token or request bodies.
pub async fn build_client(
    config: GatewayConfig,
    engine: Arc<dyn ReplyEngine>,
) -> Result<Client, StartupError> {
    let token = token(&config)?;
    Client::builder(
        token,
        GatewayIntents::GUILDS | GatewayIntents::GUILD_MESSAGES,
    )
    .event_handler(Handler::new(config, engine))
    .await
    .map_err(|_| StartupError::ClientInitializationFailed)
}

#[cfg(feature = "voice")]
pub async fn build_client_with_voice(
    config: GatewayConfig,
    voice_config: VoiceConfig,
    engine: Arc<dyn ReplyEngine>,
) -> Result<
    (
        Client,
        VoiceEndpoint,
        tokio::sync::mpsc::Receiver<VoiceFrame>,
    ),
    StartupError,
> {
    let token = token(&config)?;
    build_client_with_voice_token(config, voice_config, engine, &token).await
}

/// Native hosts pass locally fetched secrets directly, never through an environment mutation.
#[cfg(feature = "voice")]
pub async fn build_client_with_voice_token(
    config: GatewayConfig, voice_config: VoiceConfig, engine: Arc<dyn ReplyEngine>, token: &str,
) -> Result<(Client, VoiceEndpoint, tokio::sync::mpsc::Receiver<VoiceFrame>), StartupError> {
    build_client_with_voice_and_memory_token(config, voice_config, engine, token, None).await
}

#[cfg(feature = "voice")]
pub async fn build_client_with_voice_and_memory_token(
    config: GatewayConfig, voice_config: VoiceConfig, engine: Arc<dyn ReplyEngine>, token: &str,
    memory: Option<Arc<dyn crate::memory::MemoryGateway>>,
) -> Result<(Client, VoiceEndpoint, tokio::sync::mpsc::Receiver<VoiceFrame>), StartupError> {
    validate_config(&config)?;
    if token.trim().is_empty() { return Err(StartupError::MissingToken); }
    if voice_config.channels.is_empty()
        || voice_config
            .channels
            .iter()
            .any(|channel| channel.channel == 0 || !config.guilds.contains(&channel.guild))
    {
        return Err(StartupError::EmptyConfiguration);
    }
    let (voice, endpoint, frames) = VoiceRuntime::new(config.owner, &config.guilds, voice_config);
    let manager = voice.manager();
    let mut handler = Handler::new(config, engine);
    handler.voice = Some(voice);
    handler.memory = memory;
    let client = Client::builder(
        token,
        GatewayIntents::GUILDS
            | GatewayIntents::GUILD_MESSAGES
            | GatewayIntents::GUILD_VOICE_STATES,
    )
    .register_songbird_with(manager)
    .event_handler(handler)
    .await
    .map_err(|_| StartupError::ClientInitializationFailed)?;
    Ok((client, endpoint, frames))
}

fn validate_config(config: &GatewayConfig) -> Result<(), StartupError> {
    if config.owner == 0 || config.guilds.is_empty() || config.guilds.contains(&0) {
        return Err(StartupError::EmptyConfiguration);
    }
    Ok(())
}
fn token(config: &GatewayConfig) -> Result<String, StartupError> {
    validate_config(config)?;
    env::var("SOULBOT_DISCORD_TOKEN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or(StartupError::MissingToken)
}

pub(crate) fn allowed_mentions() -> CreateAllowedMentions {
    CreateAllowedMentions::new()
        .all_users(false)
        .all_roles(false)
        .everyone(false)
        .replied_user(false)
}

pub(crate) fn capped_reply(input: &str) -> String {
    let mut budget = MAX_CONTENT_UNITS;
    input
        .chars()
        .take_while(|character| {
            let units = character.len_utf16();
            if units > budget {
                false
            } else {
                budget -= units;
                true
            }
        })
        .collect()
}

fn ask_command() -> CreateCommand {
    CreateCommand::new("ask")
        .description("Ask this Soulbot character a question")
        .add_option(
            CreateCommandOption::new(
                CommandOptionType::String,
                "question",
                "What would you like to ask?",
            )
            .required(true)
            .max_length(MAX_CONTENT_UNITS as u16),
        )
}

impl Handler {
    fn new(config: GatewayConfig, engine: Arc<dyn ReplyEngine>) -> Self {
        Self {
            config,
            engine,
            capacity: Semaphore::new(4),
            bot_id: AtomicU64::new(0),
            memory: None,
            #[cfg(feature = "voice")]
            voice: None,
        }
    }

    async fn register(&self, ctx: &Context, guild: GuildId) {
        let _ = guild.create_command(&ctx.http, ask_command()).await;
        if self.memory.is_some() {
            let _ = guild.create_command(&ctx.http, crate::memory::registration()).await;
        }
        #[cfg(feature = "voice")]
        if self.voice.is_some() {
            for command in VoiceRuntime::commands() {
                let _ = guild.create_command(&ctx.http, command).await;
            }
        }
    }

    fn policy(&self, bot: Snowflake) -> DiscordPolicy {
        DiscordPolicy::new(
            bot,
            self.config.owner,
            self.config.guilds.iter().copied(),
            [],
        )
    }

    async fn response(&self, ask: Ask) -> String {
        let Ok(_permit) = self.capacity.try_acquire() else {
            return "I'm busy with other requests. Try again in a moment.".into();
        };
        match tokio::time::timeout(RESPONSE_BUDGET, self.engine.respond(ask)).await {
            Ok(Some(reply)) if !reply.trim().is_empty() => capped_reply(&reply),
            _ => "I couldn't respond. Check the local Soulbot app.".into(),
        }
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, ready: Ready) {
        self.bot_id.store(ready.user.id.get(), Ordering::Release);
        // Create/update only Soulbot's own command, never replace the guild's
        // full command set. Do not register commands in unapproved guilds.
        for installed in ready.guilds {
            if self.config.guilds.contains(&installed.id.get()) {
                self.register(&ctx, installed.id).await;
            }
        }
    }

    async fn message(&self, ctx: Context, message: Message) {
        let Some(guild) = message.guild_id else {
            return;
        };
        let bot_id = self.bot_id.load(Ordering::Acquire);
        if bot_id == 0 || !self.config.guilds.contains(&guild.get()) {
            return;
        }
        let mentions: Vec<_> = message.mentions.iter().map(|user| user.id.get()).collect();
        let Some(ask) = self.policy(bot_id).on_mention(TextEvent {
            source: Channel {
                guild: guild.get(),
                channel: message.channel_id.get(),
            },
            author: message.author.id.get(),
            message: message.id.get(),
            author_is_bot: message.author.bot,
            webhook: message.webhook_id.is_some(),
            mentions: &mentions,
            content: &message.content,
            // The Discord REST API verifies live permission before any
            // message delivery; this never sends to a model-selected channel.
            can_reply: true,
        }) else {
            return;
        };
        let output = self.response(ask).await;
        let _ = message
            .channel_id
            .send_message(
                &ctx.http,
                CreateMessage::new()
                    .reference_message(&message)
                    .content(output)
                    .allowed_mentions(allowed_mentions()),
            )
            .await;
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };
        let Some(guild) = command.guild_id else {
            return;
        };
        if !self.config.guilds.contains(&guild.get()) {
            return;
        }
        if command.data.name == crate::memory::COMMAND_NAME {
            if let Some(memory) = &self.memory {
                crate::memory::dispatch(&ctx, command, memory.as_ref(), &self.capacity).await;
            }
            return;
        }
        #[cfg(feature = "voice")]
        if let Some(voice) = self
            .voice
            .as_ref()
            .filter(|_| VoiceRuntime::matches(&command.data.name))
        {
            voice
                .dispatch(&ctx, command, self.bot_id.load(Ordering::Acquire))
                .await;
            return;
        }
        if command.data.name != "ask" {
            return;
        }
        let Some(CommandDataOptionValue::String(question)) = command
            .data
            .options
            .iter()
            .find(|option| option.name == "question")
            .map(|option| &option.value)
        else {
            return;
        };
        let Ok(ask) = self.policy(0).ask(
            Channel {
                guild: guild.get(),
                channel: command.channel_id.get(),
            },
            command.user.id.get(),
            question,
            true,
        ) else {
            return;
        };
        if command
            .create_response(
                &ctx.http,
                CreateInteractionResponse::Defer(
                    CreateInteractionResponseMessage::new().allowed_mentions(allowed_mentions()),
                ),
            )
            .await
            .is_err()
        {
            return;
        }
        let output = self.response(ask).await;
        let _ = command
            .edit_response(
                &ctx.http,
                EditInteractionResponse::new()
                    .content(output)
                    .allowed_mentions(allowed_mentions()),
            )
            .await;
    }

    #[cfg(feature = "voice")]
    async fn voice_state_update(
        &self,
        ctx: Context,
        old: Option<serenity::all::VoiceState>,
        new: serenity::all::VoiceState,
    ) {
        if let Some(voice) = &self.voice {
            voice
                .on_voice_state(&ctx, old, new, self.bot_id.load(Ordering::Acquire))
                .await;
        }
    }

    async fn guild_create(&self, ctx: Context, guild: serenity::all::Guild, is_new: Option<bool>) {
        if is_new != Some(false) && self.config.guilds.contains(&guild.id.get()) {
            self.register(&ctx, guild.id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_never_exceed_discord_unicode_budget() {
        let full = "🦋".repeat(1000);
        assert_eq!(capped_reply(&full), full);
        assert_eq!(capped_reply(&(full.clone() + "x")), full);
        assert_eq!(capped_reply(&("a".repeat(1999) + "🦋")).len(), 1999);
    }
}
