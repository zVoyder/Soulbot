//! Cloud routing is opt-in. Non-secret preferences persist locally; the
//! credentials are stored by Windows, never serialized or returned to JS.
use soulbot_core::{ChatMessage,cloud::{CloudRouter,CloudSettings,Provider,ProviderConfig,Failure,RaceLimits,start_stream_completion},voice_reply::{self,ReplyPurpose}};
use serde::Serialize;
use std::{path::PathBuf,sync::{Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::Instant};

pub(crate) struct CloudService{
    path:PathBuf,settings:Mutex<CloudSettings>,router:CloudRouter,last_route:Mutex<&'static str>,first_text_ms:AtomicU64,dialog_busy:AtomicBool,
}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct CloudState {settings:CloudSettings,providers:Vec<ProviderView>,last_route:&'static str,first_text_ms:Option<u64>}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
struct ProviderView{provider:Provider,name:&'static str,portal:&'static str,has_key:bool,status:&'static str,free_model:bool,verified_plan:&'static str}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum DialogAction{Refresh,Local,Automatic,Select(Provider),FreeOnly,PotentiallyPaid,Disable(Provider),Forget(Provider),Verify(Provider)}
impl DialogAction{
    pub(crate) fn parse(path:&str)->Option<Self>{
        let path=path.strip_prefix("/cloud-dialog/")?;
        if path=="refresh"{return Some(Self::Refresh);}
        if path=="local"{return Some(Self::Local);}
        if path=="automatic"{return Some(Self::Automatic);}
        if path=="free-only"{return Some(Self::FreeOnly);}
        if path=="potentially-paid"{return Some(Self::PotentiallyPaid);}
        let (verb,id)=path.split_once('/')?;
        let p=Provider::all().into_iter().find(|p|p.id()==id)?;
        Some(match verb{"select"=>Self::Select(p),"disable"=>Self::Disable(p),"forget"=>Self::Forget(p),"verify"=>Self::Verify(p),_=>return None})
    }
}
struct DialogGuard<'a>(&'a AtomicBool);
impl Drop for DialogGuard<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl CloudService{
    pub(crate) fn new(path:PathBuf)->Self{
        let settings=std::fs::read(&path).ok().filter(|v|v.len()<=16*1024).and_then(|v|serde_json::from_slice::<CloudSettings>(&v).ok()).filter(|s|s.validate().is_ok()).unwrap_or_default();
        Self{path,settings:Mutex::new(settings),router:CloudRouter::default(),last_route:Mutex::new("Local"),first_text_ms:AtomicU64::new(u64::MAX),dialog_busy:AtomicBool::new(false)}
    }
    fn current(&self)->Result<CloudSettings,String>{self.settings.lock().map(|s|s.clone()).map_err(|_|"Cloud settings are unavailable.".into())}
    pub(crate) fn snapshot(&self)->Result<CloudState,String>{
        let settings=self.current()?;
        let providers=settings.providers.iter().map(|p|{
            let key=p.key_slot().ok().and_then(|slot|native::read(&slot).ok());
            ProviderView{provider:p.provider,name:p.provider.name(),portal:p.provider.dev_url(),
                has_key:key.is_some(),status:self.router.state(p.provider),free_model:p.free_model(),
                verified_plan:if p.provider==Provider::OpenRouter&&p.free_model(){"Zero-priced model selected; account plan not verified"}else{"Account plan not verified"}}
        }).collect();
        Ok(CloudState{settings,providers,last_route:self.last_route.lock().map(|value|*value).unwrap_or("Local"),first_text_ms:match self.first_text_ms.load(Ordering::Acquire){u64::MAX=>None,n=>Some(n)}})
    }
    fn save(&self,settings:CloudSettings,owner:usize)->Result<(),String>{
        settings.validate()?;
        let before=self.current()?;
        // Never allow a compromised renderer to silently enable a cloud route
        // or expand a billing/destination scope. A native protected confirmation
        // precedes consequential preference changes.
        let expanded=settings.providers.iter().any(|p|before.providers.iter().find(|old|old.provider==p.provider).is_none_or(|old|
            (p.enabled&&!old.enabled)||(p.enabled&&(p.model!=old.model||p.account_or_endpoint!=old.account_or_endpoint))||
            (p.allow_paid&&!old.allow_paid)||(p.free_account_confirmed&&!old.free_account_confirmed)));
        if (settings.cloud_automatic&&(!before.cloud_automatic||settings.preferred_provider!=before.preferred_provider))||(!settings.free_only&&before.free_only)||expanded{
            native::approve(owner,"Cloud settings", "Cloud Automatic may send your Talk transcript and relevant memory to two enabled free providers at once to choose the fastest answer; both requests may count toward free quotas. Verify any free tier and disable auto-recharge in those accounts. Potentially paid or custom models may incur charges only when specifically enabled outside Free models only. Save these settings?")?;
        }
        self.persist(settings)
    }
    // Only call after a restrictive change or a completed native confirmation.
    fn persist(&self,settings:CloudSettings)->Result<(),String>{
        settings.validate()?;
        let bytes=serde_json::to_vec_pretty(&settings).map_err(|_|"Cloud settings could not be encoded.")?;
        let parent=self.path.parent().ok_or("Cloud settings directory is unavailable.")?;
        std::fs::create_dir_all(parent).map_err(|_|"Cloud settings directory could not be created.")?;
        let mut file=tempfile::NamedTempFile::new_in(parent).map_err(|_|"Cloud settings could not be prepared.")?;
        use std::io::Write;
        file.write_all(&bytes).map_err(|_|"Cloud settings could not be saved.")?;
        file.as_file().sync_all().map_err(|_|"Cloud settings could not be saved.")?;
        file.persist(&self.path).map_err(|_|"Cloud settings could not be replaced.")?;
        *self.settings.lock().map_err(|_|"Cloud settings are unavailable.")?=settings;
        self.router.clear();Ok(())
    }
    fn configuration(&self,provider:Provider)->Result<ProviderConfig,String>{
        self.current()?.providers.into_iter().find(|p|p.provider==provider).ok_or("Unknown provider.".into())
    }
    pub(crate) fn dialog_active(&self)->bool{self.dialog_busy.load(Ordering::Acquire)}
    pub(crate) fn run_dialog(&self,action:DialogAction,owner:usize)->Result<String,String>{
        if action==DialogAction::Refresh{return Ok(String::new());}
        if self.dialog_busy.swap(true,Ordering::AcqRel){return Err("An AI settings dialog is already open.".into());}
        let _guard=DialogGuard(&self.dialog_busy);
        let mut settings=self.current()?;
        match action{
            DialogAction::Refresh=>unreachable!(),
            DialogAction::Local=>{settings.cloud_automatic=false;settings.preferred_provider=None;self.persist(settings)?;if let Ok(mut route)=self.last_route.lock(){*route="Local";}Ok("Local only.".into())},
            DialogAction::Automatic|DialogAction::Select(_)=>{
                let selected=match action{DialogAction::Select(p)=>Some(p),_=>None};
                settings.cloud_automatic=true;settings.preferred_provider=selected;
                let has_route=settings.ordered().iter().any(|p|p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
                if !has_route{
                    if selected.is_some(){return Err("Configure an eligible provider and save its API key first.".into());}
                    // No configured credential can leave the machine; subsequent
                    // enabling a provider in cloud mode requires native consent.
                    self.persist(settings)?;return Ok("Cloud Automatic selected; no eligible key yet, using local fallback.".into());
                }
                self.save(settings,owner)?;Ok("AI mode selected; local fallback remains available.".into())},
            DialogAction::FreeOnly=>{settings.free_only=true;self.persist(settings)?;Ok("Free models only.".into())},
            DialogAction::PotentiallyPaid=>{
                settings.free_only=false;
                let paid_route=settings.cloud_automatic&&settings.ordered().iter().any(|p|p.allow_paid&&!p.free_model()&&p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
                // No possible paid request is introduced by this preference
                // alone. A real paid route still needs owner confirmation.
                if paid_route{self.save(settings,owner)?;}else{self.persist(settings)?;}
                Ok("Potentially billed models require separate provider approval.".into())},
            DialogAction::Disable(provider)=>{settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?.enabled=false;self.save(settings,owner)?;Ok("Provider disabled.".into())},
            DialogAction::Forget(provider)=>{self.forget_key(provider,owner)?;settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?.enabled=false;self.save(settings,owner)?;Ok("Provider key removed.".into())},
            DialogAction::Verify(provider)=>{
                native::approve(owner,"Read-only quota check","Query the selected provider for key quota metadata? This sends only authentication to that provider, not a model prompt or memories.")?;
                let quota=self.verify_key(provider)?;
                let tier=match quota.is_free_tier{Some(true)=>"Free key quota",Some(false)=>"Account is not on free quota",None=>"Account plan not reported"};
                Ok(format!("OpenRouter: {tier}; remaining key limit: {}",quota.limit_remaining.map(|n|format!("${n:.2}")).unwrap_or("not reported".into())))
            }
        }
    }
    /// One narrow local-only IPC entry: key is supplied by the user in a
    /// masked field, never returned, stored in the account's credential vault.
    /// A native prompt still fences any change to an already active cloud route.
    pub(crate) fn configure_inline(&self,provider:Provider,model:String,account_or_endpoint:String,priority:u8,key:&str,confirm_free:bool,owner:usize)->Result<CloudState,String>{
        if self.dialog_busy.swap(true,Ordering::AcqRel){return Err("An AI settings operation is already active.".into());}
        let _guard=DialogGuard(&self.dialog_busy);
        let mut settings=self.current()?;
        let mut config=self.configuration(provider)?;
        config.model=model;config.account_or_endpoint=account_or_endpoint;config.priority=priority;config.valid()?;
        config.enabled=true;config.free_account_confirmed=config.free_model()&&confirm_free;config.allow_paid=!config.free_model();
        if config.free_model()&&!confirm_free{return Err("Confirm this account has no billing or automatic recharge.".into());}
        if settings.cloud_automatic||config.allow_paid{
            native::approve(owner,"Confirm provider change",&format!("Provider: {}\nModel: {}\nEndpoint: {}\nPriority: {}\n{}\nSave API key and enable this exact provider?",config.provider.name(),config.model,config.endpoint()?.host_str().unwrap_or("provider"),config.priority,if config.allow_paid{"This model is not verified free. It may incur charges only if Free models only is disabled."}else{"Only proceed for a confirmed free or zero-spend account. Talk text may be sent to this provider."}))?;
        }
        let slot=config.key_slot()?;
        if key.is_empty(){native::read(&slot)?;}else{native::store(&slot,key)?;}
        *settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?=config;
        self.persist(settings)?;self.snapshot()
    }
    pub(crate) fn verify_key(&self,provider:Provider)->Result<soulbot_core::cloud::KeyQuota,String>{
        if provider!=Provider::OpenRouter{return Err("This provider has no supported read-only account-plan check. Review the provider dashboard.".into());}
        let key=native::read(&self.configuration(provider)?.key_slot()?)?;
        soulbot_core::cloud::openrouter_key_quota(&key)
    }
    pub(crate) fn forget_key(&self,provider:Provider,owner:usize)->Result<(),String>{
        native::approve(owner,"Remove cloud API key","Remove only this provider's saved key from Windows Credential Manager?")?;
        native::remove(&self.configuration(provider)?.key_slot()?)?;self.router.clear();Ok(())
    }
    /// Only owner-private local Talk explicitly put in cloud mode enters here.
    /// Discord participants' data and local consolidation remain on-device.
    pub(crate) fn stream(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<String>,String>{
        let settings=self.current()?;
        self.first_text_ms.store(u64::MAX,Ordering::Release);
        if !settings.cloud_automatic{if let Ok(mut route)=self.last_route.lock(){*route="Local";}return Ok(None);}
        let mut plan=voice_reply::voice_reply_plan(messages,request);
        if !matches!(plan.purpose,ReplyPurpose::Opening|ReplyPurpose::Conversation){return Ok(None);}
        crate::clock_context::add_clock(&mut plan.messages);
        let started=Instant::now();let mut measured_emit=|part:&str|{let elapsed=started.elapsed().as_millis().min(u128::from(u64::MAX-1)) as u64;let _=self.first_text_ms.compare_exchange(u64::MAX,elapsed,Ordering::AcqRel,Ordering::Acquire);emit(part)};
        self.router.route_stream(&settings,RaceLimits::default(),cancel,|p,events|{
            let slot=p.key_slot().map_err(|_|Failure::Unavailable)?;
            let Ok(key)=native::read(&slot)else{return Ok(None);};
            start_stream_completion(p,&key,&plan.messages,plan.max_tokens,events).map(Some)
        },&mut measured_emit).map(|result|{
            if let Ok(mut route)=self.last_route.lock(){*route=result.as_ref().map(|(p,_)|p.name()).unwrap_or("Local fallback");}
            result.map(|(_,text)|text)
        })
    }
    pub(crate) fn reply(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool)->Result<Option<String>,String>{
        self.stream(messages,request,cancel,&mut |_|Ok(()))
    }
}

#[cfg(all(windows,feature="discord"))]
mod native{
    use std::{ptr,slice,str};
    use zeroize::{Zeroize,Zeroizing};
    use windows_sys::Win32::{
        UI::WindowsAndMessaging::{MessageBoxW,MB_OKCANCEL,MB_ICONWARNING,MB_DEFBUTTON2,IDOK},
        Foundation::{GetLastError,ERROR_NOT_FOUND},
        Security::Credentials::{CredDeleteW,CredFree,CredReadW,CredWriteW,CREDENTIALW,CRED_PERSIST_LOCAL_MACHINE,CRED_TYPE_GENERIC}
    };
    fn wide(text:&str)->Vec<u16>{text.encode_utf16().chain([0]).collect()}
    pub(super) fn approve(owner:usize,title:&str,message:&str)->Result<(),String>{
        if owner==0{return Err("Soulbot window unavailable for secure confirmation.".into());}
        let title=wide(title);let text=wide(message);
        let rc=unsafe{MessageBoxW(owner as *mut std::ffi::c_void,text.as_ptr(),title.as_ptr(),MB_OKCANCEL|MB_ICONWARNING|MB_DEFBUTTON2)};
        if rc==IDOK{Ok(())}else{Err("Cloud setting change cancelled.".into())}
    }
    fn valid_key(text:&str)->bool{!text.is_empty()&&text.len()<=1024&&text.bytes().all(|b|b.is_ascii_graphic())}
    struct Credential(*mut CREDENTIALW);
    impl Drop for Credential{
        fn drop(&mut self){unsafe{
            let row=&mut *self.0;
            if !row.CredentialBlob.is_null()&&row.CredentialBlobSize>0{slice::from_raw_parts_mut(row.CredentialBlob,row.CredentialBlobSize as usize).zeroize();}
            CredFree(self.0.cast());
        }}
    }
    pub(super) fn read(slot:&str)->Result<Zeroizing<String>,String>{
        let target=wide(slot);let mut allocation=ptr::null_mut();
        if unsafe{CredReadW(target.as_ptr(),CRED_TYPE_GENERIC,0,&mut allocation)}==0||allocation.is_null(){return Err("Provider key is not configured.".into());}
        let owner=Credential(allocation);let row=unsafe{&*owner.0};
        if row.CredentialBlob.is_null()||row.CredentialBlobSize==0||row.CredentialBlobSize>1024{return Err("Invalid stored provider key.".into());}
        let text=str::from_utf8(unsafe{slice::from_raw_parts(row.CredentialBlob,row.CredentialBlobSize as usize)}).map_err(|_|"Invalid stored provider key.")?;
        if !valid_key(text){return Err("Invalid stored provider key.".into());}
        Ok(Zeroizing::new(text.to_owned()))
    }
    pub(super) fn store(slot:&str,key:&str)->Result<(),String>{
        if !valid_key(key){return Err("Invalid API key.".into());}
        let mut target=wide(slot);
        let mut user=wide("Soulbot provider API key");
        let mut bytes=Zeroizing::new(key.as_bytes().to_vec());
        let row=CREDENTIALW{Type:CRED_TYPE_GENERIC,TargetName:target.as_mut_ptr(),CredentialBlobSize:bytes.len() as u32,CredentialBlob:bytes.as_mut_ptr(),Persist:CRED_PERSIST_LOCAL_MACHINE,UserName:user.as_mut_ptr(),..Default::default()};
        if unsafe{CredWriteW(&row,0)}==0{return Err("Windows could not save the key.".into());}
        Ok(())
    }
    pub(super) fn remove(slot:&str)->Result<(),String>{
        let target=wide(slot);
        if unsafe{CredDeleteW(target.as_ptr(),CRED_TYPE_GENERIC,0)}==0&&unsafe{GetLastError()}!=ERROR_NOT_FOUND{return Err("Windows could not remove this key.".into());}Ok(())
    }
}
#[cfg(not(all(windows,feature="discord")))]
mod native{
    pub(super) fn approve(_: usize,_:&str,_:&str)->Result<(),String>{Err("Windows confirmation unavailable.".into())}
    pub(super) fn read(_: &str)->Result<String,String>{Err("Windows Credential Manager unavailable.".into())}
    pub(super) fn store(_: &str,_:&str)->Result<(),String>{Err("Windows Credential Manager unavailable.".into())}
    pub(super) fn remove(_: &str)->Result<(),String>{Err("Windows Credential Manager unavailable.".into())}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn renderer_can_only_request_fixed_native_dialog_actions(){
        assert!(DialogAction::parse("/cloud-dialog/configure/groq").is_none());
        assert_eq!(DialogAction::parse("/cloud-dialog/automatic"),Some(DialogAction::Automatic));
        for invalid in ["/cloud-dialog/configure/groq/extra","/cloud-dialog/configure/custom?secret=x","/cloud-dialog/unknown/groq","/cloud-dialog/forget/discord","/cloud-dialog/shell","/cloud-dialog/configure/https://evil.example"]{
            assert!(DialogAction::parse(invalid).is_none());
        }
    }
    #[test]fn local_default_and_persisted_metadata_never_contain_keys(){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("cloud-providers.json");
        let store=CloudService::new(path.clone());
        let defaults=store.current().unwrap();
        assert!(!defaults.cloud_automatic);assert!(defaults.free_only);
        assert!(defaults.providers.iter().all(|p|!p.enabled));
        store.save(defaults,0).unwrap();
        let raw=std::fs::read_to_string(path).unwrap();
        assert!(!raw.contains("\"apiKey\""));assert!(!raw.contains("\"secret\""));
    }
    #[test]fn restrictive_mode_changes_do_not_require_native_dialogs(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("cloud-providers.json");
        let store=CloudService::new(path.clone());let mut settings=store.current().unwrap();
        settings.cloud_automatic=true;settings.preferred_provider=Some(Provider::Gemini);settings.free_only=false;store.persist(settings).unwrap();
        assert!(store.run_dialog(DialogAction::Local,0).is_ok());assert!(store.run_dialog(DialogAction::FreeOnly,0).is_ok());
        let restored=CloudService::new(path.clone()).current().unwrap();assert!(!restored.cloud_automatic&&restored.free_only&&restored.preferred_provider.is_none());
        let store=CloudService::new(path);assert!(store.run_dialog(DialogAction::Automatic,0).is_ok());assert!(store.current().unwrap().cloud_automatic);
        assert!(store.run_dialog(DialogAction::PotentiallyPaid,0).is_ok());assert!(!store.current().unwrap().free_only);
    }
    #[test]fn malformed_metadata_fails_closed_to_local(){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("cloud-providers.json");
        std::fs::write(&path,"{\"cloudAutomatic\":true,\"freeOnly\":false,\"providers\":[]}").unwrap();
        let store=CloudService::new(path);
        assert!(!store.current().unwrap().cloud_automatic);
    }
}
