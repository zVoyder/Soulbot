//! Optional native Discord lifecycle. Credentials never cross the renderer boundary.
use crate::update_service::ActivityLease;
#[path="discord_memory.rs"]
mod discord_memory;
use discord_memory::DiscordMemory;
use serde::{Deserialize, Serialize};
use soulbot_core::{ChatMessage, TalkRuntime, discord::{Ask, Channel}};
use soulbot_discord::{
    gateway::{GatewayConfig, ReplyEngine, build_client_with_voice_and_memory_token, build_discovered_client},
    invite::{InviteApplication, InviteError, verify_application, DEVELOPER_PORTAL},
    turn_bridge::{self, VoiceTurnConfig, VoiceTurnEvents},
    voice::{VoiceConfig, VoiceEndpoint, VoiceDiagnostics},
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::sync::watch;

const STARTUP_LIMIT: Duration = Duration::from_secs(20);
const STOP_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DiscordSettings {
    // Strings preserve Discord snowflakes above JavaScript's safe integer range.
    pub owner: String,
    pub guilds: Vec<String>,
    pub rooms: Vec<DiscordRoom>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DiscordRoom { pub guild: String, pub channel: String }

struct Approved { gateway: GatewayConfig, voice: VoiceConfig }
enum HostScope { Fixed(Approved), Discovered(InviteApplication) }

fn snowflake(id: &str) -> Option<u64> {
    if id.is_empty() || id.len() > 20 || id.starts_with('0') || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok().filter(|id| *id != 0)
}
impl DiscordSettings {
    fn validated(&self) -> Option<Approved> {
        if self.guilds.is_empty() || self.guilds.len() > 32 || self.rooms.is_empty() || self.rooms.len() > 64 { return None; }
        let owner = snowflake(&self.owner)?;
        let guilds = self.guilds.iter().map(|id| snowflake(id)).collect::<Option<BTreeSet<_>>>()?;
        let channels = self.rooms.iter().map(|room| {
            let guild = snowflake(&room.guild)?;
            let channel = snowflake(&room.channel)?;
            guilds.contains(&guild).then_some(Channel {guild,channel})
        }).collect::<Option<BTreeSet<_>>>()?;
        Some(Approved {gateway:GatewayConfig {owner,guilds},voice:VoiceConfig {channels}})
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DiscordPhase { #[default] Off, Starting, GatewayTaskRunning, Stopping, Error }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DiscordFailure {
    InvalidSettings, AlreadyRunning, WindowsCredentialManagerUnavailable, MissingToken,
    RejectedCredential, CredentialOperationFailed, GatewayUnavailable, GatewayStopped, Internal,
    PersonalApplicationRequired, AuthorizationCodeRequired, BrowserUnavailable, SetupCanceled,
}
#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscordStatus { pub phase: DiscordPhase, pub error: Option<DiscordFailure> }

#[derive(Default)]
struct State {
    status: DiscordStatus,
    stop: Option<watch::Sender<bool>>,
    credential_busy: bool,
    retry_credential: bool,
    memory_live: Option<Arc<AtomicBool>>,
    endpoint: Option<VoiceEndpoint>,
}
pub(crate) struct MemoryConfig {pub path:PathBuf,pub persona:String}
#[derive(Default)]
pub(crate) struct DiscordService {state:Arc<Mutex<State>>}

impl DiscordService {
    pub fn snapshot(&self) -> DiscordStatus {
        self.state.lock().map(|state| state.status).unwrap_or(DiscordStatus {
            phase:DiscordPhase::Error,error:Some(DiscordFailure::Internal),
        })
    }
    pub fn diagnostics(&self) -> Option<VoiceDiagnostics> {
        self.state.lock().ok()?.endpoint.as_ref().map(VoiceEndpoint::diagnostics)
    }
    fn reserve_credentials(&self) -> Result<CredentialReservation<'_>, DiscordFailure> {
        let mut state = self.state.lock().map_err(|_| DiscordFailure::Internal)?;
        if state.stop.is_some() || state.credential_busy { return Err(DiscordFailure::AlreadyRunning); }
        state.credential_busy=true;
        Ok(CredentialReservation(&self.state))
    }
    pub fn configure_native(&self) -> Result<bool, DiscordFailure> {
        let _reservation=self.reserve_credentials()?;
        let saved=native::prompt_and_save()?;
        if saved {if let Ok(mut state)=self.state.lock(){state.retry_credential=false;}}
        Ok(saved)
    }
    pub fn open_developer_portal(&self) -> Result<(),DiscordFailure>{
        native::open_browser(DEVELOPER_PORTAL)
    }
    pub fn forget_credential(&self) -> Result<(), DiscordFailure> {
        let _reservation=self.reserve_credentials()?;
        native::remove()
    }
    /// Explicit click opens only Discord's official Developer Portal / Bot
    /// authorization endpoint. Native credential prompts and HTTP secrets
    /// never cross the renderer IPC boundary.
    pub async fn prepare_invite(&self) -> Result<InviteApplication, DiscordFailure> {
        let (retry, running) = {
            let state = self.state.lock().map_err(|_|DiscordFailure::Internal)?;
            (state.retry_credential, state.stop.is_some())
        };
        let token = tokio::task::spawn_blocking(native::read).await.map_err(|_|DiscordFailure::Internal)?;
        let token = match token {
            Ok(token) if !retry || running => token,
            Ok(_) | Err(DiscordFailure::MissingToken | DiscordFailure::RejectedCredential) => {
                let _reservation = self.reserve_credentials()?;
                let token = tokio::task::spawn_blocking(|| {
                    native::open_browser(DEVELOPER_PORTAL)?;
                    if !native::prompt_and_save()? { return Err(DiscordFailure::SetupCanceled); }
                    native::read()
                }).await.map_err(|_|DiscordFailure::Internal)??;
                token
            }
            Err(error) => return Err(error),
        };
        let application = tokio::time::timeout(STARTUP_LIMIT, verify_application(token.as_str()))
            .await.map_err(|_|DiscordFailure::GatewayUnavailable)?
            .map_err(|error| {
                if let Ok(mut state)=self.state.lock() { state.retry_credential = true; }
                match error {
                    InviteError::Connection => DiscordFailure::RejectedCredential,
                    InviteError::PersonalApplicationRequired => DiscordFailure::PersonalApplicationRequired,
                    InviteError::UnsupportedInstall => DiscordFailure::AuthorizationCodeRequired,
                }
            })?;
        if let Ok(mut state)=self.state.lock() {state.retry_credential = false;}
        let url=application.url();
        tokio::task::spawn_blocking(move||native::open_browser(&url))
            .await.map_err(|_|DiscordFailure::Internal)??;
        Ok(application)
    }

    /// User-selected reconnect: access only the existing credential, no browser
    /// invite or credential prompt. The token never leaves native code.
    pub async fn prepare_host(&self) -> Result<InviteApplication, DiscordFailure> {
        let token=tokio::task::spawn_blocking(native::read).await.map_err(|_|DiscordFailure::Internal)??;
        tokio::time::timeout(STARTUP_LIMIT,verify_application(token.as_str())).await
            .map_err(|_|DiscordFailure::GatewayUnavailable)?
            .map_err(|err| match err {
                InviteError::Connection=>DiscordFailure::RejectedCredential,
                InviteError::PersonalApplicationRequired=>DiscordFailure::PersonalApplicationRequired,
                InviteError::UnsupportedInstall=>DiscordFailure::AuthorizationCodeRequired,
            })
    }

    pub fn is_hosting(&self) -> bool {
        self.state.lock().is_ok_and(|s| s.stop.is_some())
    }

    pub fn start_discovered(&self, application: InviteApplication, runtime: Arc<dyn TalkRuntime>,
        character: VoiceTurnConfig, events: Arc<dyn VoiceTurnEvents>, activity: Arc<ActivityLease>, memory:MemoryConfig) -> Result<(),DiscordFailure>
    {
        self.start_scope(HostScope::Discovered(application), runtime, character, events, activity, memory)
    }

    pub fn start(&self, settings: DiscordSettings, runtime: Arc<dyn TalkRuntime>,
        character: VoiceTurnConfig, events: Arc<dyn VoiceTurnEvents>, activity: Arc<ActivityLease>, memory:MemoryConfig) -> Result<(),DiscordFailure>
    {
        let approved=settings.validated().ok_or(DiscordFailure::InvalidSettings)?;
        self.start_scope(HostScope::Fixed(approved),runtime,character,events,activity,memory)
    }

    fn start_scope(&self, approved:HostScope,runtime:Arc<dyn TalkRuntime>,character:VoiceTurnConfig,
        events:Arc<dyn VoiceTurnEvents>,activity:Arc<ActivityLease>,memory:MemoryConfig)->Result<(),DiscordFailure> {
        if character.character_name.trim().is_empty() { return Err(DiscordFailure::InvalidSettings); }
        let executor=tokio::runtime::Handle::try_current().map_err(|_|DiscordFailure::Internal)?;
        let (stop, listen)=watch::channel(false);
        let mut state=self.state.lock().map_err(|_|DiscordFailure::Internal)?;
        if state.stop.is_some() || state.credential_busy { return Err(DiscordFailure::AlreadyRunning); }
        state.status=DiscordStatus {phase:DiscordPhase::Starting,error:None};
        state.stop=Some(stop);
        let live=Arc::new(AtomicBool::new(true));
        state.memory_live=Some(Arc::clone(&live));
        let store=Arc::clone(&self.state);
        executor.spawn(async move {
            let voice_consent_path = memory.path.parent().map(|directory| directory.join("discord-voice-consent"));
            let adapter=Arc::new(DiscordMemory::new(
                memory.path,memory.persona,Arc::clone(&runtime),Arc::from(character.soul.as_str()),
                Arc::clone(&activity), Arc::clone(&live),
            ));
            let _activity=activity;
            let result=run(approved,runtime,character,events,listen,&store,adapter,voice_consent_path).await;
            live.store(false,Ordering::Release);
            if let Ok(mut state)=store.lock(){
                let stopping=state.status.phase==DiscordPhase::Stopping;
                state.stop.take();
                state.memory_live.take();
                state.endpoint.take();
                state.status=match result {
                    Err(error) if !stopping=>DiscordStatus {phase:DiscordPhase::Error,error:Some(error)},
                    _=>DiscordStatus::default(),
                };
            }
        });
        Ok(())
    }
    pub fn stop(&self) {
        if let Ok(mut state)=self.state.lock() {
            if let Some(live)=&state.memory_live {live.store(false,Ordering::Release);}
            if let Some(task)=&state.stop {
                let _=task.send(true);
                state.status=DiscordStatus {phase:DiscordPhase::Stopping,error:None};
            } else {state.status=DiscordStatus::default();}
        }
    }
}
impl Drop for DiscordService {fn drop(&mut self){self.stop();}}
struct CredentialReservation<'a>(&'a Mutex<State>);
impl Drop for CredentialReservation<'_>{
    fn drop(&mut self){if let Ok(mut s)=self.0.lock(){s.credential_busy=false;}}
}
struct Interrupt(Arc<AtomicBool>);
impl Drop for Interrupt {fn drop(&mut self){self.0.store(true,Ordering::Release);}}
struct LocalText {runtime:Arc<dyn TalkRuntime>,soul:Arc<str>}
#[async_trait::async_trait]
impl ReplyEngine for LocalText {
    async fn respond(&self, ask: Ask) -> Option<String> {
        let runtime=Arc::clone(&self.runtime);
        let soul=Arc::clone(&self.soul);
        let cancel=Interrupt(Arc::new(AtomicBool::new(false)));
        let signal=Arc::clone(&cancel.0);
        tokio::task::spawn_blocking(move||runtime.reply(&[
            ChatMessage {role:"system",content:soul.chars().take(8000).collect()},
            ChatMessage {role:"user",content:ask.prompt.chars().take(8000).collect()},
        ],&signal)).await.ok()?.ok()
    }
}
async fn run(approved:HostScope,runtime:Arc<dyn TalkRuntime>,character:VoiceTurnConfig,
    events:Arc<dyn VoiceTurnEvents>,mut stop:watch::Receiver<bool>,status:&Mutex<State>,
    adapter:Arc<DiscordMemory>,voice_consent_path:Option<PathBuf>) -> Result<(),DiscordFailure>
{
    let token=tokio::select!{
        biased;
        _=stop.changed()=>return Ok(()),
        result=tokio::task::spawn_blocking(native::read)=>result.map_err(|_|DiscordFailure::Internal)??,
    };
    let engine=Arc::new(LocalText {runtime:Arc::clone(&runtime),soul:Arc::from(character.soul.as_str())});
    let (mut client,endpoint,frames)=tokio::select!{
        biased;
        _=stop.changed()=>return Ok(()),
        result=tokio::time::timeout(STARTUP_LIMIT,async {
            match approved {
                HostScope::Fixed(approved) => build_client_with_voice_and_memory_token(
                    approved.gateway,approved.voice,engine,token.as_str(),Some(adapter)).await,
                HostScope::Discovered(expected) => {
                    // Credential changes between installation and start cannot bind a different bot.
                    if verify_application(token.as_str()).await.ok() != Some(expected) {
                        return Err(soulbot_discord::gateway::StartupError::ClientInitializationFailed);
                    }
                    build_discovered_client(expected.owner,engine,token.as_str(),Some(adapter)).await
                }
            }
        })=>{
            result.map_err(|_|DiscordFailure::GatewayUnavailable)?.map_err(|_|DiscordFailure::GatewayUnavailable)?
        }
    };
    drop(token); // Serenity owns a separate in-memory secret for the connection.
    if let Some(path) = voice_consent_path { endpoint.set_voice_consent_store(path); }
    {
        let mut state=status.lock().map_err(|_|DiscordFailure::Internal)?;
        if state.status.phase==DiscordPhase::Stopping { return Ok(()); }
        state.endpoint=Some(endpoint.clone());
    }
    let shutdown=endpoint.clone();
    let shards=client.shard_manager.clone();
    let mut gateway=tokio::spawn(async move{client.start().await});
    let mut bridge=tokio::spawn(turn_bridge::run(frames,endpoint,runtime,events,character));
    // Do not announce a connected gateway until the actual authenticated
    // Serenity READY event arrives. On timeout, fail with useful local status.
    let initial=tokio::select!{
        biased;
        _=stop.changed()=>Some(Ok(())),
        _=&mut gateway=>Some(Err(DiscordFailure::GatewayStopped)),
        _=&mut bridge=>Some(Err(DiscordFailure::GatewayStopped)),
        result=tokio::time::timeout(STARTUP_LIMIT,shutdown.wait_gateway_ready())=>{
            if matches!(result,Ok(true)) {
                if let Ok(mut state)=status.lock(){
                    if state.status.phase==DiscordPhase::Stopping {Some(Ok(()))}
                    else {state.status.phase=DiscordPhase::GatewayTaskRunning;None}
                }else{Some(Err(DiscordFailure::Internal))}
            }else{Some(Err(DiscordFailure::GatewayUnavailable))}
        }
    };
    let reason=match initial {Some(reason)=>reason,None=>tokio::select!{
        biased;
        _=stop.changed()=>Ok(()),
        _=&mut gateway=>Err(DiscordFailure::GatewayStopped),
        _=&mut bridge=>Err(DiscordFailure::GatewayStopped),
    }};
    // Permanently revoke capture before attempting graceful disconnect.
    let _=tokio::time::timeout(STOP_LIMIT,shutdown.shutdown()).await;
    bridge.abort();
    let _=tokio::time::timeout(STOP_LIMIT,shards.shutdown_all()).await;
    if !gateway.is_finished() && tokio::time::timeout(STOP_LIMIT,&mut gateway).await.is_err(){gateway.abort();}
    reason
}
fn valid_token(token:&str)->bool{
    (16..=256).contains(&token.len())&&token.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'))
}
#[cfg(windows)]
mod native {
    use super::{DiscordFailure,valid_token};
    use std::{mem::size_of,ptr,slice,str};
    use windows_sys::Win32::{
        Foundation::{GetLastError,ERROR_CANCELLED,ERROR_NOT_FOUND},
        Security::Credentials::{
            CredDeleteW,CredFree,CredReadW,CredUIPromptForCredentialsW,CredWriteW,CREDENTIALW,CREDUI_INFOW,
            CREDUI_FLAGS_ALWAYS_SHOW_UI,CREDUI_FLAGS_DO_NOT_PERSIST,CREDUI_FLAGS_GENERIC_CREDENTIALS,
            CREDUI_FLAGS_KEEP_USERNAME,CRED_PERSIST_LOCAL_MACHINE,CRED_TYPE_GENERIC,
        },
    };
    use zeroize::{Zeroize,Zeroizing};
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    const TARGET:&str="Soulbot/DiscordBot";
    const USER:&str="Soulbot Discord bot";
    fn wide(text:&str)->Vec<u16>{text.encode_utf16().chain([0]).collect()}
    pub(super) fn open_browser(url:&str)->Result<(),DiscordFailure> {
        let verb=wide("open");
        let target=wide(url);
        // SAFETY: fixed official HTTPS URLs, valid NUL-terminated strings.
        let result=unsafe{ShellExecuteW(ptr::null_mut(),verb.as_ptr(),target.as_ptr(),ptr::null(),ptr::null(),1)};
        if result as isize <= 32 {Err(DiscordFailure::BrowserUnavailable)} else {Ok(())}
    }
    struct NativeCredential(*mut CREDENTIALW);
    impl Drop for NativeCredential {
        fn drop(&mut self){
            // SAFETY: this wrapper owns the allocation returned by CredReadW.
            unsafe{
                let row=&mut *self.0;
                if !row.CredentialBlob.is_null()&&row.CredentialBlobSize!=0 {
                    slice::from_raw_parts_mut(row.CredentialBlob,row.CredentialBlobSize as usize).zeroize();
                }
                CredFree(self.0.cast());
            }
        }
    }
    pub(super) fn read()->Result<Zeroizing<String>,DiscordFailure>{
        let target=wide(TARGET);
        let mut allocation=ptr::null_mut();
        // SAFETY: target is NUL terminated and allocation is a valid out pointer.
        if unsafe{CredReadW(target.as_ptr(),CRED_TYPE_GENERIC,0,&mut allocation)}==0 {
            return Err(if unsafe{GetLastError()}==ERROR_NOT_FOUND{DiscordFailure::MissingToken}else{DiscordFailure::CredentialOperationFailed});
        }
        if allocation.is_null(){return Err(DiscordFailure::CredentialOperationFailed);}
        let owner=NativeCredential(allocation);
        // SAFETY: owner keeps the CredReadW allocation live.
        let row=unsafe{&*owner.0};
        if row.CredentialBlob.is_null()||row.CredentialBlobSize==0||row.CredentialBlobSize>256{return Err(DiscordFailure::RejectedCredential);}
        let bytes=unsafe{slice::from_raw_parts(row.CredentialBlob,row.CredentialBlobSize as usize)};
        let text=str::from_utf8(bytes).map_err(|_|DiscordFailure::RejectedCredential)?;
        if !valid_token(text){return Err(DiscordFailure::RejectedCredential);}
        Ok(Zeroizing::new(text.to_owned()))
    }
    pub(super) fn prompt_and_save()->Result<bool,DiscordFailure>{
        let target=wide(TARGET);
        let caption=wide("Soulbot | Connect your Discord bot");
        let text=wide("In the Discord Developer Portal, create your own application and open its Bot tab. Copy the bot token here. Never enter your Discord account password. Windows stores the token locally.");
        let mut user=wide(USER);user.resize(257,0);
        let mut password=Zeroizing::new(vec![0_u16;257]);
        let mut save=0;
        let info=CREDUI_INFOW {
            cbSize:size_of::<CREDUI_INFOW>() as u32,pszMessageText:text.as_ptr(),pszCaptionText:caption.as_ptr(),..Default::default()
        };
        // SAFETY: buffers remain valid for the duration of the blocking native modal.
        let result=unsafe{CredUIPromptForCredentialsW(&info,target.as_ptr(),ptr::null(),0,
            user.as_mut_ptr(),user.len() as u32,password.as_mut_ptr(),password.len() as u32,&mut save,
            CREDUI_FLAGS_GENERIC_CREDENTIALS|CREDUI_FLAGS_DO_NOT_PERSIST|CREDUI_FLAGS_ALWAYS_SHOW_UI|CREDUI_FLAGS_KEEP_USERNAME)};
        if result==ERROR_CANCELLED {return Ok(false);}
        if result!=0{return Err(DiscordFailure::CredentialOperationFailed);}
        let end=password.iter().position(|&n|n==0).ok_or(DiscordFailure::RejectedCredential)?;
        let mut ascii=Zeroizing::new(Vec::with_capacity(end));
        for &n in &password[..end] {ascii.push(u8::try_from(n).map_err(|_|DiscordFailure::RejectedCredential)?);}
        if !str::from_utf8(&ascii).is_ok_and(valid_token){return Err(DiscordFailure::RejectedCredential);}
        let mut target=target;
        let row=CREDENTIALW{
            Type:CRED_TYPE_GENERIC,TargetName:target.as_mut_ptr(),CredentialBlobSize:ascii.len() as u32,
            CredentialBlob:ascii.as_mut_ptr(),Persist:CRED_PERSIST_LOCAL_MACHINE,UserName:user.as_mut_ptr(),..Default::default()
        };
        // SAFETY: all buffers remain valid and Windows copies them into local user credential storage.
        if unsafe{CredWriteW(&row,0)}==0{return Err(DiscordFailure::CredentialOperationFailed);}
        Ok(true)
    }
    pub(super) fn remove()->Result<(),DiscordFailure>{
        let target=wide(TARGET);
        // SAFETY: target is a live NUL-terminated UTF-16 string.
        if unsafe{CredDeleteW(target.as_ptr(),CRED_TYPE_GENERIC,0)}==0&&unsafe{GetLastError()}!=ERROR_NOT_FOUND{
            return Err(DiscordFailure::CredentialOperationFailed);
        }
        Ok(())
    }
}
#[cfg(not(windows))]
mod native {
    use super::DiscordFailure;
    use zeroize::Zeroizing;
    pub(super) fn open_browser(_: &str)->Result<(),DiscordFailure>{Err(DiscordFailure::WindowsCredentialManagerUnavailable)}
    pub(super) fn read()->Result<Zeroizing<String>,DiscordFailure>{Err(DiscordFailure::WindowsCredentialManagerUnavailable)}
    pub(super) fn prompt_and_save()->Result<bool,DiscordFailure>{Err(DiscordFailure::WindowsCredentialManagerUnavailable)}
    pub(super) fn remove()->Result<(),DiscordFailure>{Err(DiscordFailure::WindowsCredentialManagerUnavailable)}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn exact_ids_and_allowlist(){
        let settings=DiscordSettings {owner:"175928847299117063".into(),guilds:vec!["10".into()],rooms:vec![DiscordRoom{guild:"10".into(),channel:"100".into()}]};
        assert_eq!(settings.validated().unwrap().gateway.owner,175928847299117063);
        assert!(DiscordSettings{guilds:vec!["20".into()],..settings}.validated().is_none());
        for malformed in [" 100","01","0","1e2","18446744073709551616"]{assert_eq!(snowflake(malformed),None);}
    }
    #[test] fn defaults_off(){
        let service=DiscordService::default();
        assert_eq!(service.snapshot().phase,DiscordPhase::Off);
        service.stop();
        assert_eq!(service.snapshot().phase,DiscordPhase::Off);
        assert!(!valid_token("fake token with spaces"));
        assert!(!valid_token("a.b.c"));
        assert!(valid_token("FakeTestSegment1.Second_2.Third-3"));
    }
}

#[cfg(test)]
mod memory_shutdown_tests {
    use super::*;
    #[test] fn stop_revokes_memory_immediately_before_gateway_shutdown() {
        let service=DiscordService::default();
        let marker=Arc::new(AtomicBool::new(true));
        let (stop,waiting)=watch::channel(false);
        {
            let mut state=service.state.lock().unwrap();
            state.stop=Some(stop); state.memory_live=Some(marker.clone());
            state.status.phase=DiscordPhase::GatewayTaskRunning;
        }
        service.stop();
        assert!(!marker.load(Ordering::Acquire));
        assert!(*waiting.borrow());
        assert_eq!(service.snapshot().phase,DiscordPhase::Stopping);
    }
}
