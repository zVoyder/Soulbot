//! Official Discord guild installation for a local, personally owned application.
//! No access token, arbitrary application ID or owner ID is accepted from the UI.
use serenity::all::{Http, Permissions};

pub const DEVELOPER_PORTAL: &str = "https://discord.com/developers/applications";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InviteApplication { pub application: u64, pub owner: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteError { Connection, PersonalApplicationRequired, UnsupportedInstall }

fn invite_permissions() -> Permissions {
    Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::SEND_MESSAGES_IN_THREADS |
        Permissions::READ_MESSAGE_HISTORY | Permissions::CONNECT | Permissions::SPEAK
}

impl InviteApplication {
    pub fn url(self) -> String {
        format!("https://discord.com/oauth2/authorize?client_id={}&scope=bot%20applications.commands&permissions={}&integration_type=0", self.application, invite_permissions().bits())
    }
}

fn verified_identity(
    application: u64, account: u64, is_bot: bool, owner: Option<u64>,
    is_team: bool, code_grant: bool,
) -> Result<InviteApplication, InviteError> {
    if code_grant { return Err(InviteError::UnsupportedInstall); }
    let owner=owner.filter(|id| *id!=0).ok_or(InviteError::PersonalApplicationRequired)?;
    if is_team || !is_bot || application == 0 || account != application {
        return Err(InviteError::PersonalApplicationRequired);
    }
    Ok(InviteApplication {application,owner})
}

pub async fn verify_application(token: &str) -> Result<InviteApplication, InviteError> {
    let api = Http::new(token);
    let application = api.get_current_application_info().await.map_err(|_| InviteError::Connection)?;
    let user = api.get_current_user().await.map_err(|_| InviteError::Connection)?;
    // A callback-less bot installation must not require an OAuth authorization code.
    verified_identity(application.id.get(), user.id.get(), user.bot,
        application.owner.as_ref().filter(|owner| !owner.bot).map(|owner| owner.id.get()),
        application.team.is_some(), application.bot_require_code_grant)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn application_and_owner_must_be_verified_from_the_bot_account() {
        assert_eq!(verified_identity(100,100,true,Some(42),false,false),
            Ok(InviteApplication {application:100,owner:42}));
        for denied in [
            verified_identity(100,101,true,Some(42),false,false),
            verified_identity(100,100,false,Some(42),false,false),
            verified_identity(100,100,true,None,false,false),
            verified_identity(100,100,true,Some(42),true,false),
        ] {
            assert_eq!(denied,Err(InviteError::PersonalApplicationRequired));
        }
        assert_eq!(verified_identity(100,100,true,Some(42),false,true),Err(InviteError::UnsupportedInstall));
    }
    #[test]
    fn official_guild_install_url_has_no_secret_and_no_administrator() {
        let app = InviteApplication { application: 175928847299117063, owner: 99 };
        let url = app.url();
        assert!(url.starts_with("https://discord.com/oauth2/authorize?client_id=175928847299117063&"));
        assert!(url.contains("scope=bot%20applications.commands"));
        assert!(url.ends_with("&integration_type=0"));
        assert!(!invite_permissions().contains(Permissions::ADMINISTRATOR));
        assert!(invite_permissions().contains(Permissions::CONNECT | Permissions::SPEAK));
        assert!(!url.contains("token"));
        assert!(!url.contains("guild_id"));
    }
}
