//! Private notes are a separate ephemeral Discord slash flow. Public mentions,
//! ordinary /ask and voice cannot read private notes. The distinct optional
//! familiarity methods expose only a consent-fenced first-contact boolean.
use serenity::all::{
    CommandDataOption, CommandDataOptionValue, CommandInteraction, CommandOptionType, Context,
    CreateCommand, CreateCommandOption, CreateInteractionResponse, CreateInteractionResponseMessage,
    EditInteractionResponse,
};
use serenity::async_trait;
use std::time::Duration;
use tokio::sync::Semaphore;

const MEMORY_TIME_LIMIT: Duration = Duration::from_secs(60);
pub(crate) const COMMAND_NAME: &str = "memory";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryScope {
    PortablePersonal,
    ExactRoom,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MemoryAction {
    Enable,
    DisableAndErase,
    Save { label: String, summary: String },
    Forget { label: String },
    Review { page: usize },
    Ask { question: String },
    NamesEnable { observed:Option<String> },
    NamesDisable,
    NamesReview { observed:Option<String> },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemoryRequest {
    pub scope: MemoryScope,
    pub action: MemoryAction,
}

/// Only the ephemeral interaction handler constructs this trusted identity.
/// App adapters cannot supply a different account or route for a command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrivateContext {
    account: u64,
    guild: u64,
    channel: u64,
}

impl PrivateContext {
    pub fn account(self) -> u64 { self.account }
    pub fn guild(self) -> u64 { self.guild }
    pub fn channel(self) -> u64 { self.channel }
}

/// Authenticated Discord account identity for the separate first-contact
/// marker. Only gateway/voice adapters can construct it. Its API cannot
/// fetch notes, aliases, transcripts or other private data.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ContactIdentity(PrivateContext);
impl ContactIdentity {
    pub(crate) fn new(account:u64,guild:u64,channel:u64)->Option<Self>{
        (account!=0&&guild!=0&&channel!=0).then_some(Self(PrivateContext{account,guild,channel}))
    }
    pub fn account(self)->u64{self.0.account}
    pub fn guild(self)->u64{self.0.guild}
    pub fn channel(self)->u64{self.0.channel}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ContactMarker { pub enabled:bool,pub known:bool,pub revision:i64 }

#[async_trait]
pub trait ReplyFence: Send + Sync {
    /// Called directly before editing the private reply, after inference.
    async fn still_allowed(&self) -> bool;
}

pub struct MemoryReply {
    pub content: String,
    /// Mandatory for any reply containing remembered information.
    fence: Option<Box<dyn ReplyFence>>,
}

impl MemoryReply {
    pub fn notice(content: impl Into<String>) -> Self {
        Self { content:content.into(), fence:None }
    }
    pub fn confidential(content: impl Into<String>, fence: impl ReplyFence + 'static) -> Self {
        Self { content:content.into(), fence:Some(Box::new(fence)) }
    }
    async fn authorized_content(self, requires_fence: bool) -> String {
        if let Some(fence) = self.fence {
            if !fence.still_allowed().await {
                return "Memory changed before this answer was sent. Try again if you still want it.".into();
            }
        } else if requires_fence {
            // Do not trust an adapter to choose the right constructor for secret
            // data. Reject unfenced payloads for all memory read operations.
            return "Memory is not available for this request.".into();
        }
        self.content
    }
}

#[async_trait]
pub trait MemoryGateway: Send + Sync + 'static {
    async fn execute(&self, context: PrivateContext, request: MemoryRequest) -> MemoryReply;
    // Optional separate durable contact adapter; unsupported hosts safely
    // retain only the transient contact indicator.
    async fn contact_marker(&self,_identity:ContactIdentity)->Option<ContactMarker>{None}
    async fn set_contact_enabled(&self,_identity:ContactIdentity,_enabled:bool)->Option<ContactMarker>{None}
    async fn remember_contact(&self,_identity:ContactIdentity,_revision:i64)->bool{false}
    async fn clear_voice_archive(&self,_guild:u64,_speaker:u64)->bool{false}
    async fn revoke_linked_voice_memory(&self,_guild:u64,_speaker:u64)->bool{false}
}

pub(crate) fn registration() -> CreateCommand {
    let scope = || CreateCommandOption::new(
        CommandOptionType::String, "scope", "Where these notes may be used in private replies",
    ).required(true)
        .add_string_choice("Portable personal (your account across enabled servers)", "portable")
        .add_string_choice("This exact server and room only", "room");
    let sub = |name, description| CreateCommandOption::new(CommandOptionType::SubCommand,name,description).add_sub_option(scope());
    let label = || CreateCommandOption::new(CommandOptionType::String,"label","Short label: letters, digits, hyphens or underscores")
        .required(true).max_length(80);
    CreateCommand::new(COMMAND_NAME).description("Private character notes, never included in public chat or voice")
        .add_option(sub("enable","Opt in to memory with this exact scope"))
        .add_option(sub("names-enable","Opt in to saving observed display names from these private name commands"))
        .add_option(sub("names-disable","Disable and erase all observed names in this exact scope"))
        .add_option(sub("names-review","Privately review observed names and refresh your current display label"))
        .add_option(sub("disable","Turn off memory and delete all notes in this exact scope"))
        .add_option(sub("save","Save one short note you are approving, not a transcript")
            .add_sub_option(label())
            .add_sub_option(CreateCommandOption::new(CommandOptionType::String,"summary","Short fact or preference that may be remembered")
                .required(true).max_length(480)))
        .add_option(sub("forget","Delete one memory note by label").add_sub_option(label()))
        .add_option(sub("review","Review a page of your own character notes privately")
            .add_sub_option(CreateCommandOption::new(CommandOptionType::Integer,"page","Page number").min_int_value(1).max_int_value(16)))
        .add_option(sub("ask","Ask privately using your consented notes from this scope")
            .add_sub_option(CreateCommandOption::new(CommandOptionType::String,"question","Question to ask in a private reply").required(true).max_length(1800)))
}

fn arg<'a>(options: &'a [CommandDataOption], title: &str) -> Option<&'a CommandDataOptionValue> {
    let mut items = options.iter().filter(|option| option.name == title);
    let value = &items.next()?.value;
    items.next().is_none().then_some(value)
}

fn parse(options: &[CommandDataOption]) -> Option<MemoryRequest> {
    let [subcommand] = options else { return None };
    let CommandDataOptionValue::SubCommand(options) = &subcommand.value else { return None };
    let text = |name, max| match arg(options,name)? {
        CommandDataOptionValue::String(value) if !value.trim().is_empty() && value.len() <= max => Some(value.trim().to_owned()),
        _ => None,
    };
    let scope = match text("scope",8)?.as_str() {
        "portable" => MemoryScope::PortablePersonal,
        "room" => MemoryScope::ExactRoom,
        _ => return None,
    };
    let action = match subcommand.name.as_str() {
        "enable" if options.len()==1 => MemoryAction::Enable,
        "names-enable" if options.len()==1 => MemoryAction::NamesEnable{observed:None},
        "names-disable" if options.len()==1 => MemoryAction::NamesDisable,
        "names-review" if options.len()==1 => MemoryAction::NamesReview{observed:None},
        "disable" if options.len()==1 => MemoryAction::DisableAndErase,
        "save" if options.len()==3 => MemoryAction::Save{label:text("label",80)?,summary:text("summary",480)?},
        "forget" if options.len()==2 => MemoryAction::Forget{label:text("label",80)?},
        "review" if options.len()==1 => MemoryAction::Review{page:1},
        "review" if options.len()==2 => match arg(options,"page")? {
            CommandDataOptionValue::Integer(page) if (1..=16).contains(page) => MemoryAction::Review{page:*page as usize},
            _ => return None,
        },
        "ask" if options.len()==2 => MemoryAction::Ask{question:text("question",1800)?},
        _ => return None,
    };
    Some(MemoryRequest {scope,action})
}

#[cfg(feature="voice")]
pub(crate) fn revokes_portable_contact(command:&CommandInteraction)->bool{
    !command.user.bot&&matches!(parse(&command.data.options),
        Some(MemoryRequest{scope:MemoryScope::PortablePersonal,action:MemoryAction::DisableAndErase}))
}

// A name is obtained from the authenticated interaction's own account, not
// command arguments, a model, a mentioned user, or a voice transcript.
fn observed_name(raw:&str)->Option<String>{
    let raw=raw.trim();
    if raw.is_empty()||raw.len()>160||raw.contains('@')||raw.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return None;}
    Some(raw.to_owned())
}
/// Never call the memory adapter until Discord accepts an ephemeral response.
/// There is intentionally no fallback to sending a normal channel message.
pub(crate) async fn dispatch(
    ctx:&Context,
    command:CommandInteraction,
    service:&dyn MemoryGateway,
    capacity:&Semaphore,
) {
    let Some(guild)=command.guild_id else {return};
    if command.user.bot {return;}
    let identity=PrivateContext {
        account:command.user.id.get(),guild:guild.get(),channel:command.channel_id.get(),
    };
    if command.create_response(&ctx.http,CreateInteractionResponse::Defer(
        CreateInteractionResponseMessage::new().ephemeral(true).allowed_mentions(crate::gateway::allowed_mentions()),
    )).await.is_err(){return;}

    let response=match parse(&command.data.options) {
        Some(mut request)=>{
            if let MemoryAction::NamesEnable{observed}|MemoryAction::NamesReview{observed}=&mut request.action{
                *observed=command.member.as_deref().and_then(|member|member.nick.as_deref()).and_then(observed_name)
                    .or_else(||command.user.global_name.as_deref().and_then(observed_name))
                    .or_else(||observed_name(&command.user.name));
            }
            let model=matches!(request.action,MemoryAction::Ask{..});
            let reveal=model||matches!(request.action,MemoryAction::Review{..}|MemoryAction::NamesReview{..});
            let permit=if model{capacity.try_acquire().ok()}else{None};
            if model&&permit.is_none(){
                "Soulbot is busy. Try again in a moment.".into()
            } else {
                tokio::time::timeout(MEMORY_TIME_LIMIT,async{
                    service.execute(identity,request).await.authorized_content(reveal).await
                }).await.unwrap_or_else(|_|"The private request timed out.".into())
            }
        }
        None=>"Select a valid private memory action and scope.".into(),
    };
    let _=command.edit_response(&ctx.http,EditInteractionResponse::new()
        .content(crate::gateway::capped_reply(&response)).allowed_mentions(crate::gateway::allowed_mentions())).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fence(bool);
    #[async_trait]
    impl ReplyFence for Fence {
        async fn still_allowed(&self)->bool { self.0 }
    }
    #[test]fn observed_display_labels_reject_email_controls_and_bidi(){
        assert_eq!(observed_name(" Nickname ").as_deref(),Some("Nickname"));
        assert!(observed_name("name@example.test").is_none());assert!(observed_name("bad\nlabel").is_none());assert!(observed_name("a\u{202e}b").is_none());
    }
    #[tokio::test]
    async fn no_secret_leaves_a_missing_or_revoked_fence(){
        assert_eq!(MemoryReply::confidential("private",Fence(true)).authorized_content(true).await,"private");
        assert!(!MemoryReply::confidential("private",Fence(false)).authorized_content(true).await.contains("private"));
        assert!(!MemoryReply::notice("private").authorized_content(true).await.contains("private"));
        assert_eq!(MemoryReply::notice("Saved.").authorized_content(false).await,"Saved.");
    }
}
