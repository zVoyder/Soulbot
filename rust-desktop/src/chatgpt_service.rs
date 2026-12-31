//! Local ChatGPT plan accounts. Only display data leaves the Rust process.
//! Windows DPAPI encrypts all credentials for the current Windows user; a
//! process-lifetime file lock serializes access/refresh across installations.
use serde::Serialize;
#[derive(Clone,Serialize,Default)]
#[serde(rename_all="camelCase")]
pub(crate) struct PlanView {pub available:bool,pub active:Option<usize>,pub accounts:Vec<AccountView>,pub models:Vec<soulbot_core::chatgpt_plan::Model>,pub selected_model:String,pub message:String,pub first_use:bool,pub pending_registration:bool,pub routing_status:String}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct AccountView{pub index:usize,pub label:String,pub connected:bool,pub permission_missing:bool}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum PlanAction{Connect,Reconnect,Select(usize),SignOut,ClearPending,RefreshModels,Model(usize),ManageUsage,ManageConnection,UsePlan,WelcomeDismiss}
impl PlanAction{
    pub(crate) fn parse(path:&str)->Option<Self>{Some(match path{
        "chatgpt-connect"=>Self::Connect,"chatgpt-reconnect"=>Self::Reconnect,"chatgpt-sign-out"=>Self::SignOut,"chatgpt-clear-pending"=>Self::ClearPending,"chatgpt-models"=>Self::RefreshModels,"chatgpt-usage"=>Self::ManageUsage,"chatgpt-connection"=>Self::ManageConnection,"chatgpt-use"=>Self::UsePlan,"chatgpt-welcome-dismiss"=>Self::WelcomeDismiss,
        _=>{let (kind,index)=path.split_once('/')?;let index=index.parse::<usize>().ok()?;if index>127{return None;}match kind{"chatgpt-account"=>Self::Select(index),"chatgpt-model"=>Self::Model(index),_=>return None}}
    })}
}

#[cfg(all(windows,feature="discord"))]
mod implementation {
    use super::*;
    use soulbot_core::chatgpt_plan::{self,Profile};
    use serde::Deserialize;
    use std::{fs::{self,File,OpenOptions},io::{Read,Write},path::PathBuf,ptr,sync::Mutex};
    use windows_sys::Win32::{Foundation::LocalFree,Security::Cryptography::{CryptProtectData,CryptUnprotectData,CRYPT_INTEGER_BLOB,CRYPTPROTECT_UI_FORBIDDEN},UI::Shell::ShellExecuteW};
    use zeroize::{Zeroize,Zeroizing};
    const MAX_STORE:usize=8*1024*1024;
    const MAX_ACCOUNTS:usize=32;
    #[derive(Serialize,Deserialize)]
    struct Vault{host_id:String,active:Option<usize>,profiles:Vec<Profile>,#[serde(default)] welcome_dismissed:bool,#[serde(default)] pending_client:Option<String>}
    impl Vault{
        fn new()->Result<Self,String>{Ok(Self{host_id:chatgpt_plan::generate_host_id()?,active:None,profiles:Vec::new(),welcome_dismissed:false,pending_client:None})}
        fn active(&self)->Option<&Profile>{self.active.and_then(|i|self.profiles.get(i))}
        fn active_mut(&mut self)->Option<&mut Profile>{self.active.and_then(|i|self.profiles.get_mut(i))}
    }
    struct Blob(CRYPT_INTEGER_BLOB);
    impl Drop for Blob{fn drop(&mut self){unsafe{if !self.0.pbData.is_null(){if self.0.cbData>0{std::slice::from_raw_parts_mut(self.0.pbData,self.0.cbData as usize).zeroize();}LocalFree(self.0.pbData.cast());}}}}
    fn dpapi(data:&[u8],encrypt:bool)->Result<Zeroizing<Vec<u8>>,String>{
        if data.is_empty()||data.len()>MAX_STORE{return Err("Invalid local ChatGPT account store.".into());}
        let input=CRYPT_INTEGER_BLOB{cbData:data.len() as u32,pbData:data.as_ptr() as *mut u8};let mut output=Blob(CRYPT_INTEGER_BLOB::default());
        let success=unsafe{if encrypt{CryptProtectData(&input,ptr::null(),ptr::null(),ptr::null(),ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output.0)}else{CryptUnprotectData(&input,ptr::null_mut(),ptr::null(),ptr::null(),ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output.0)}};
        if success==0||output.0.pbData.is_null()||output.0.cbData==0||output.0.cbData as usize>MAX_STORE{return Err("Windows could not protect or recover ChatGPT account credentials.".into());}
        Ok(Zeroizing::new(unsafe{std::slice::from_raw_parts(output.0.pbData,output.0.cbData as usize)}.to_vec()))
    }
    fn open_url(url:&str)->Result<(),String>{
        // Only the typed OAuth URL generated in core and fixed management URLs
        // ever reach this method; no arbitrary URL is accepted from the renderer.
        let u=url.encode_utf16().chain([0]).collect::<Vec<_>>();let verb="open".encode_utf16().chain([0]).collect::<Vec<_>>();
        let code=unsafe{ShellExecuteW(ptr::null_mut(),verb.as_ptr(),u.as_ptr(),ptr::null(),ptr::null(),1)};
        if code as isize<=32{Err("Could not open your default browser.".into())}else{Ok(())}
    }
    struct Store{path:PathBuf,_exclusive:File,vault:Vault}
    impl Store{
        fn open(path:PathBuf)->Result<Self,String>{
            fs::create_dir_all(path.parent().ok_or("Missing account directory.")?).map_err(|_|"Could not prepare ChatGPT account directory.")?;
            let guard=OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path.with_extension("lock")).map_err(|_|"Could not lock ChatGPT account store.")?;
            guard.try_lock().map_err(|_|"ChatGPT account store is already open in another Soulbot instance.")?;
            let vault=match File::open(&path){Ok(f)=>{let mut secured=Vec::new();f.take(MAX_STORE as u64+1).read_to_end(&mut secured).map_err(|_|"Could not read ChatGPT account store.")?;let data=dpapi(&secured,false)?;let v:Vault=serde_json::from_slice(&data).map_err(|_|"Invalid ChatGPT account store.")?;if v.profiles.len()>MAX_ACCOUNTS||v.active.is_some_and(|i|i>=v.profiles.len()){return Err("Invalid ChatGPT account store.".into());}v},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Vault::new()?,Err(_)=>return Err("Could not read ChatGPT account store.".into())};
            let store=Self{path,_exclusive:guard,vault};if !store.path.exists(){store.persist()?;}Ok(store)
        }
        fn persist(&self)->Result<(),String>{
            let serialized=Zeroizing::new(serde_json::to_vec(&self.vault).map_err(|_|"Could not encode ChatGPT account store.")?);
            let encrypted=dpapi(&serialized,true)?;let mut f=tempfile::NamedTempFile::new_in(self.path.parent().unwrap()).map_err(|_|"Could not save ChatGPT credentials.")?;
            f.write_all(&encrypted).and_then(|_|f.as_file().sync_all()).map_err(|_|"Could not save ChatGPT credentials.")?;f.persist(&self.path).map_err(|_|"Could not replace the protected ChatGPT account store.")?;Ok(())
        }
        fn token(&mut self)->Result<Zeroizing<String>,String>{
            let account=self.vault.active_mut().ok_or("Connect a ChatGPT account first.")?;
            let before=account.connected();let result=chatgpt_plan::access_token(account);let cleared=before&&!account.connected();if cleared{self.persist()?;}let (access,updated)=result?;if updated{if let Err(error)=self.persist(){if let Some(p)=self.vault.active_mut(){p.clear_credentials();}return Err(error);}}Ok(access)
        }
        fn refresh_models(&mut self)->Result<(),String>{let token=self.token()?;let models=chatgpt_plan::list_models(&token)?;let p=self.vault.active_mut().ok_or("Select a ChatGPT account first.")?;p.models=models;if !p.model_available(){p.selected_model=p.models.first().map(|m|m.slug.clone()).unwrap_or_default();}self.persist()}
    }
    pub(crate) struct PlanService{store:Mutex<Result<Store,String>>}
    impl PlanService{
        pub(crate) fn new(path:PathBuf)->Self{Self{store:Mutex::new(Store::open(path))}}
        pub(crate) fn view(&self)->PlanView{
            let Ok(lock)=self.store.try_lock() else{return PlanView{available:true,message:"ChatGPT account operation in progress.".into(),..Default::default()};};
            let store=match lock.as_ref(){Ok(s)=>s,Err(e)=>return PlanView{message:e.clone(),..Default::default()}};let p=store.vault.active();
            PlanView{available:true,active:store.vault.active,accounts:store.vault.profiles.iter().enumerate().map(|(i,a)|AccountView{index:i,label:format!("{} · {}",a.label,if a.email.is_empty(){"ChatGPT account"}else{&a.email}),connected:a.connected(),permission_missing:a.plan_permission_missing()}).collect(),models:p.map(|a|a.models.clone()).unwrap_or_default(),selected_model:p.map(|a|a.selected_model.clone()).unwrap_or_default(),message:if p.is_some_and(|a|a.connected()){ "ChatGPT plan usage granted. Inference uses your plan limits and any credits explicitly allowed in ChatGPT settings.".into()}else if p.is_some_and(|a|a.plan_permission_missing()){"Signed in, but ChatGPT plan usage permission was not granted. Enable usage to make AI requests.".into()}else{"Connect ChatGPT in your default browser. No API key is required.".into()},first_use:!store.vault.welcome_dismissed&&p.is_some_and(|a|a.connected()),pending_registration:store.vault.pending_client.is_some(),routing_status:String::new()}
        }
        pub(crate) fn selected_model(&self)->Option<String>{self.store.try_lock().ok()?.as_ref().ok()?.vault.active().filter(|a|a.connected()&&a.model_available()).map(|a|a.selected_model.clone())}
        pub(crate) fn token(&self,model:&str)->Result<Zeroizing<String>,String>{
            let mut lock=self.store.try_lock().map_err(|_|"ChatGPT account operation in progress.")?;let store=lock.as_mut().map_err(|e|e.clone())?;
            if !store.vault.active().is_some_and(|a|a.connected()&&a.model_available()&&a.selected_model==model){return Err("Selected ChatGPT model or account changed. Reconnect in settings.".into());}store.token()
        }
        pub(crate) fn run(&self,action:PlanAction)->Result<String,String>{
            if action==PlanAction::ManageUsage{open_url(chatgpt_plan::MANAGE_USAGE)?;return Ok("ChatGPT usage settings opened.".into());}
            if action==PlanAction::ManageConnection{open_url(chatgpt_plan::MANAGE_CONNECTION)?;return Ok("ChatGPT connection management guidance opened.".into());}
            let mut lock=self.store.lock().map_err(|_|"ChatGPT account store unavailable.")?;let s=lock.as_mut().map_err(|e|e.clone())?;
            match action{
                PlanAction::Connect|PlanAction::Reconnect=>{
                    let old=if action==PlanAction::Reconnect{Some(s.vault.active.ok_or("Select a connection first.")?)}else{None};
                    if old.is_none()&&s.vault.profiles.len()>=MAX_ACCOUNTS{return Err("ChatGPT connection limit reached.".into());}
                    let host=s.vault.host_id.clone();
                    let mut profile=if let Some(i)=old{chatgpt_plan::sign_in(&host,s.vault.profiles.get(i),None,open_url,|_|Ok(()))?}else{
                        let pending=s.vault.pending_client.clone();
                        chatgpt_plan::sign_in(&host,None,pending.as_deref(),open_url,|id|{s.vault.pending_client=Some(id.into());s.persist()})?
                    };
                    if let Some(i)=old{s.vault.profiles[i]=profile;s.vault.active=Some(i);}else{let i=s.vault.profiles.len();profile.label=format!("Connection {}",i+1);s.vault.profiles.push(profile);s.vault.active=Some(i);s.vault.pending_client=None;}
                    s.persist()?;if !s.vault.active().is_some_and(|p|p.connected()){return Ok("ChatGPT signed in, but plan usage was not granted. Enable ChatGPT plan usage or choose another provider.".into());}match s.refresh_models(){Ok(())=>Ok("ChatGPT connected. Select a model and enable the provider in Cloud Automatic.".into()),Err(_)=>Ok("ChatGPT connected, but the model catalog is unavailable. Try Refresh models.".into())}
                },
                PlanAction::Select(i)=>{if i>=s.vault.profiles.len(){return Err("Unknown ChatGPT connection.".into());}s.vault.active=Some(i);s.persist()?;if s.vault.active().is_some_and(|a|a.connected()){s.refresh_models()?;}Ok("ChatGPT connection selected. Enable the provider when ready.".into())},
                PlanAction::ClearPending=>{s.vault.pending_client=None;s.persist()?;Ok("Incomplete ChatGPT registration cleared locally.".into())},
                PlanAction::SignOut=>{let p=s.vault.active_mut().ok_or("Select a ChatGPT connection first.")?;let revoked=chatgpt_plan::revoke(p);p.clear_credentials();s.persist()?;if revoked.is_err(){Ok("Signed out locally; remote revocation was not confirmed. Disconnect Soulbot in ChatGPT settings.".into())}else{Ok("ChatGPT signed out.".into())}},
                PlanAction::RefreshModels=>{s.refresh_models()?;Ok("ChatGPT models refreshed.".into())},
                PlanAction::Model(i)=>{let p=s.vault.active_mut().ok_or("Connect a ChatGPT account first.")?;let model=p.models.get(i).ok_or("Unknown ChatGPT model.")?;p.selected_model=model.slug.clone();s.persist()?;Ok("ChatGPT model selected.".into())},
                PlanAction::WelcomeDismiss=>{s.vault.welcome_dismissed=true;s.persist()?;Ok("ChatGPT account ready.".into())},
                PlanAction::UsePlan=>Err("Enable the ChatGPT plan provider from AI providers.".into()),
                PlanAction::ManageUsage|PlanAction::ManageConnection=>unreachable!(),
            }
        }
    }
}
#[cfg(all(windows,feature="discord"))]pub(crate) use implementation::PlanService;
#[cfg(not(all(windows,feature="discord")))]
pub(crate) struct PlanService;
#[cfg(not(all(windows,feature="discord")))]
impl PlanService{
    pub(crate) fn new(_:std::path::PathBuf)->Self{Self}
    pub(crate) fn view(&self)->PlanView{PlanView{message:"ChatGPT account storage requires the Windows Soulbot build.".into(),..Default::default()}}
    pub(crate) fn selected_model(&self)->Option<String>{None}
    pub(crate) fn token(&self,_:&str)->Result<String,String>{Err("ChatGPT plan unavailable.".into())}
    pub(crate) fn run(&self,_:PlanAction)->Result<String,String>{Err("ChatGPT plan unavailable.".into())}
}
#[cfg(test)]mod tests{use super::*;#[test]fn no_secret_or_url_can_enter_native_navigation(){assert_eq!(PlanAction::parse("chatgpt-connect"),Some(PlanAction::Connect));assert_eq!(PlanAction::parse("chatgpt-account/0"),Some(PlanAction::Select(0)));for p in ["chatgpt-account/128","chatgpt-account/-1","chatgpt-model/1?token=x","chatgpt-connect/https://evil.example","chatgpt-usage/evil.example"]{assert!(PlanAction::parse(p).is_none());}}}
