//! Private notes are scoped to authenticated accounts. Public mentions and
//! group voice cannot read private notes. The single memory slash action
//! clears the invoker's data after an ephemeral confirmation.
use serenity::all::{
    CommandOptionType, CreateCommand, CreateCommandOption,
};
use serenity::async_trait;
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
    /// Combined explicit Discord permission. Private account memory remains
    /// separate from public/group replies; the platform label is authenticated.
    async fn conversation_consent(&self,_identity:ContactIdentity,_enabled:bool,_observed:Option<String>)->bool{false}
    async fn clear_personal_memory(&self,_identity:ContactIdentity)->bool{false}
    async fn contact_marker(&self,_identity:ContactIdentity)->Option<ContactMarker>{None}
    async fn set_contact_enabled(&self,_identity:ContactIdentity,_enabled:bool)->Option<ContactMarker>{None}
    async fn remember_contact(&self,_identity:ContactIdentity,_revision:i64)->bool{false}
    async fn clear_voice_archive(&self,_guild:u64,_speaker:u64)->bool{false}
    async fn revoke_linked_voice_memory(&self,_guild:u64,_speaker:u64)->bool{false}
}

pub(crate) fn registration() -> CreateCommand {
    CreateCommand::new(COMMAND_NAME).description("Erase your own private companion memory")
        .add_option(CreateCommandOption::new(CommandOptionType::SubCommand,"clear","Confirm deletion of your own memory"))
}

// A name is obtained from the authenticated interaction's own account, not
// command arguments, a model, a mentioned user, or a voice transcript.
pub(crate) fn observed_name(raw:&str)->Option<String>{
    let raw=raw.trim();
    if raw.is_empty()||raw.len()>160||raw.contains('@')||raw.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')){return None;}
    Some(raw.to_owned())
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
