//! Cloud routing is opt-in. Non-secret preferences persist locally; the
//! credentials are stored by Windows, never serialized or returned to JS.
use soulbot_core::{ChatMessage,cloud::{CloudRouter,CloudSettings,Provider,ProviderConfig,Failure,RaceLimits,start_stream_completion},voice_reply::{self,ReplyPurpose}};
use serde::Serialize;
use std::{path::PathBuf,sync::{Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::Instant};

pub(crate) struct CloudService{
    path:PathBuf,settings:Mutex<CloudSettings>,router:CloudRouter,last_route:Mutex<String>,first_text_ms:AtomicU64,attempt_ms:AtomicU64,dialog_busy:AtomicBool,
}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct CloudState {settings:CloudSettings,providers:Vec<ProviderView>,last_route:String,first_text_ms:Option<u64>,attempt_ms:Option<u64>}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
struct ProviderView{provider:Provider,name:&'static str,portal:&'static str,has_key:bool,status:&'static str,free_model:bool,verified_plan:&'static str}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum DialogAction{Refresh,Local,Automatic,FreeOnly,PotentiallyPaid,RaceOn,RaceOff,Enable(Provider),Disable(Provider),Forget(Provider),Verify(Provider)}
impl DialogAction{
    pub(crate) fn parse(path:&str)->Option<Self>{
        let path=path.strip_prefix("/cloud-dialog/")?;
        if path=="refresh"{return Some(Self::Refresh);}
        if path=="local"{return Some(Self::Local);}
        if path=="automatic"{return Some(Self::Automatic);}
        if path=="free-only"{return Some(Self::FreeOnly);}
        if path=="potentially-paid"{return Some(Self::PotentiallyPaid);}
        if path=="race-on"{return Some(Self::RaceOn);}
        if path=="race-off"{return Some(Self::RaceOff);}
        let (verb,id)=path.split_once('/')?;
        let p=Provider::all().into_iter().find(|p|p.id()==id)?;
        Some(match verb{"enable"=>Self::Enable(p),"disable"=>Self::Disable(p),"forget"=>Self::Forget(p),"verify"=>Self::Verify(p),_=>return None})
    }
}
struct DialogGuard<'a>(&'a AtomicBool);
impl Drop for DialogGuard<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl CloudService{
    pub(crate) fn new(path:PathBuf)->Self{
        let mut settings=std::fs::read(&path).ok().filter(|v|v.len()<=16*1024).and_then(|v|serde_json::from_slice::<CloudSettings>(&v).ok()).filter(|s|s.validate().is_ok()).unwrap_or_default();
        // Migrate the already-authorized automatic free route from the
        // previous UI. Its initial activation or provider save required
        // native approval and a real saved credential. Never infer paid approval.
        if settings.cloud_automatic&&settings.preferred_provider.is_none()&&settings.free_only&&settings.ordered().iter().any(|p|p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok())){
            settings.cloud_mode_approved=true;
        }
        // Old fixed-provider configurations must not silently expand to
        // other providers. A user can choose Automatic explicitly now.
        if settings.preferred_provider.is_some(){settings.preferred_provider=None;settings.cloud_automatic=false;settings.cloud_mode_approved=false;}
        Self{path,settings:Mutex::new(settings),router:CloudRouter::default(),last_route:Mutex::new("Local".into()),first_text_ms:AtomicU64::new(u64::MAX),attempt_ms:AtomicU64::new(u64::MAX),dialog_busy:AtomicBool::new(false)}
    }
    pub(crate) fn current(&self)->Result<CloudSettings,String>{self.settings.lock().map(|s|s.clone()).map_err(|_|"Cloud settings are unavailable.".into())}
    pub(crate) fn snapshot(&self)->Result<CloudState,String>{
        let settings=self.current()?;
        let providers=settings.providers.iter().map(|p|{
            let key=p.key_slot().ok().and_then(|slot|native::read(&slot).ok());
            ProviderView{provider:p.provider,name:p.provider.name(),portal:p.provider.dev_url(),
                has_key:key.is_some(),status:self.router.state(p.provider),free_model:p.free_model(),
                verified_plan:if p.provider==Provider::OpenRouter&&p.free_model(){"Zero-priced model selected; account plan not verified"}else{"Account plan not verified"}}
        }).collect();
        Ok(CloudState{settings,providers,last_route:self.last_route.lock().map(|value|value.clone()).unwrap_or("Local".into()),first_text_ms:match self.first_text_ms.load(Ordering::Acquire){u64::MAX=>None,n=>Some(n)},attempt_ms:match self.attempt_ms.load(Ordering::Acquire){u64::MAX=>None,n=>Some(n)}})
    }
    fn save(&self,mut settings:CloudSettings,owner:usize)->Result<(),String>{
        settings.validate()?;
        let before=self.current()?;
        // Never allow a compromised renderer to silently enable a cloud route
        // or expand a billing/destination scope. A native protected confirmation
        // precedes consequential preference changes.
        let expanded=settings.providers.iter().any(|p|before.providers.iter().find(|old|old.provider==p.provider).is_none_or(|old|
            (p.enabled&&!old.enabled)||(p.enabled&&(p.model!=old.model||p.account_or_endpoint!=old.account_or_endpoint))||
            (p.allow_paid&&!old.allow_paid)||(p.free_account_confirmed&&!old.free_account_confirmed)));
        let paid_route=settings.cloud_automatic&&!settings.free_only&&settings.ordered().iter().any(|p|p.allow_paid&&!p.free_model()&&p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
        let needs_cloud=settings.cloud_automatic&&!before.cloud_mode_approved;
        let needs_paid=paid_route&&!before.paid_mode_approved;
        if needs_cloud||needs_paid||expanded{
            native::approve(owner,"Cloud settings", "Cloud Automatic sends your Talk transcript and relevant memory to enabled providers. When parallel requests are enabled, two free providers may receive the same request; both may count toward quota. Verify any free tier and disable auto-recharge in those accounts. Potentially paid or custom models may incur charges only when specifically enabled outside Free models only. Save these settings?")?;
            if settings.cloud_automatic{settings.cloud_mode_approved=true;}
            if paid_route{settings.paid_mode_approved=true;}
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
            DialogAction::Local=>{settings.cloud_automatic=false;settings.preferred_provider=None;self.persist(settings)?;if let Ok(mut route)=self.last_route.lock(){*route="Local".into();}Ok("Local only.".into())},
            DialogAction::Automatic=>{
                settings.cloud_automatic=true;settings.preferred_provider=None;
                let has_route=settings.ordered().iter().any(|p|p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
                if !has_route{
                    // No configured credential can leave the machine; subsequent
                    // enabling a provider in cloud mode requires native consent.
                    self.persist(settings)?;return Ok("Cloud Automatic selected; no eligible key yet, using local fallback.".into());
                }
                self.save(settings,owner)?;Ok("AI mode selected; local fallback remains available.".into())},
            DialogAction::FreeOnly=>{settings.free_only=true;settings.paid_mode_approved=false;self.persist(settings)?;Ok("Free models only.".into())},
            DialogAction::RaceOn|DialogAction::RaceOff=>{settings.race_free=action==DialogAction::RaceOn;self.persist(settings)?;Ok(if action==DialogAction::RaceOn{"Parallel free-provider race enabled; both requests may count toward quota."}else{"Sequential provider fallback enabled."}.into())},
            DialogAction::PotentiallyPaid=>{
                settings.free_only=false;
                let paid_route=settings.cloud_automatic&&settings.ordered().iter().any(|p|p.allow_paid&&!p.free_model()&&p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
                // No possible paid request is introduced by this preference
                // alone. A real paid route still needs owner confirmation.
                if paid_route{self.save(settings,owner)?;}else{self.persist(settings)?;}
                Ok("Potentially billed models require separate provider approval.".into())},
            DialogAction::Enable(provider)=>{
                let config=settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?;
                native::read(&config.key_slot()?)?;
                config.enabled=true;
                if !config.eligible(settings.free_only){return Err("This saved provider is not eligible in the current billing mode.".into());}
                // A saved, confirmed free account is the same exact endpoint and credential.
                // Re-enabling it is a direct user choice, not a new account or paid scope.
                if config.allow_paid||(settings.cloud_automatic&&!settings.cloud_mode_approved){self.save(settings,owner)?;}else{self.persist(settings)?;}
                Ok("Provider enabled using saved key.".into())
            },
            DialogAction::Disable(provider)=>{
                settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?.enabled=false;
                if settings.preferred_provider==Some(provider){settings.preferred_provider=None;settings.cloud_automatic=false;}
                self.persist(settings)?;Ok("Provider disabled; key preserved.".into())},
            DialogAction::Forget(provider)=>{self.forget_key(provider,owner)?;settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?.enabled=false;if settings.preferred_provider==Some(provider){settings.preferred_provider=None;settings.cloud_automatic=false;}self.persist(settings)?;Ok("Provider key removed.".into())},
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
        let prior=self.configuration(provider)?;
        let mut config=prior.clone();
        let prior_has_key=prior.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok());
        config.model=model;config.account_or_endpoint=account_or_endpoint;config.priority=priority;config.valid()?;
        config.enabled=prior.enabled||!prior_has_key;config.free_account_confirmed=config.free_model()&&confirm_free;config.allow_paid=!config.free_model();
        if config.free_model()&&!confirm_free{return Err("Confirm this account has no billing or automatic recharge.".into());}
        let same_saved_scope=key.is_empty()&&(prior.model==config.model||(prior.free_model()&&config.free_model()&&prior.free_account_confirmed&&config.free_account_confirmed))&&prior.account_or_endpoint==config.account_or_endpoint&&prior.free_account_confirmed==config.free_account_confirmed&&prior.allow_paid==config.allow_paid&&native::read(&config.key_slot()?).is_ok();
        if (settings.cloud_automatic&&config.enabled&&(!same_saved_scope||!settings.cloud_mode_approved))||(config.allow_paid&&!same_saved_scope){
            native::approve(owner,"Confirm provider change",&format!("Provider: {}\nModel: {}\nEndpoint: {}\nPriority: {}\n{}\nSave API key and enable this exact provider?",config.provider.name(),config.model,config.endpoint()?.host_str().unwrap_or("provider"),config.priority,if config.allow_paid{"This model is not verified free. It may incur charges only if Free models only is disabled."}else{"Only proceed for a confirmed free or zero-spend account. Talk text may be sent to this provider."}))?;
            if settings.cloud_automatic&&config.enabled{settings.cloud_mode_approved=true;if config.allow_paid&&!settings.free_only{settings.paid_mode_approved=true;}}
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
    pub(crate) fn stream(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(String,String)>,String>{
        self.stream_scoped(messages,request,cancel,&||true,&mut |_|{},emit)
    }
    pub(crate) fn stream_scoped(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,allow_cloud:&dyn Fn()->bool,source:&mut dyn FnMut(&str),emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(String,String)>,String>{
        let settings=self.current()?;
        self.first_text_ms.store(u64::MAX,Ordering::Release);self.attempt_ms.store(u64::MAX,Ordering::Release);
        if !settings.cloud_automatic||!allow_cloud(){if let Ok(mut route)=self.last_route.lock(){*route="Local".into();}return Ok(None);}
        let mut plan=voice_reply::voice_reply_plan(messages,request);
        if !matches!(plan.purpose,ReplyPurpose::Opening|ReplyPurpose::Conversation|ReplyPurpose::GroupDecision){return Ok(None);}
        if plan.purpose!=ReplyPurpose::GroupDecision{crate::clock_context::add_clock(&mut plan.messages);}
        let started=Instant::now();let mut missing=Vec::new();
        let mut measured_emit=|part:&str|{if !allow_cloud(){return Err("Cloud reply scope changed.".into());}let elapsed=started.elapsed().as_millis().min(u128::from(u64::MAX-1)) as u64;let _=self.first_text_ms.compare_exchange(u64::MAX,elapsed,Ordering::AcqRel,Ordering::Acquire);emit(part)};
        let result=self.router.route_stream_with_source(&settings,RaceLimits::default(),cancel,|p,events|{
            if !allow_cloud(){return Err(Failure::Cancelled);}
            let slot=p.key_slot().map_err(|_|Failure::Unavailable)?;
            let Ok(key)=native::read(&slot)else{missing.push(p.provider);return Ok(None);};
            // Recheck the live authorization immediately before dispatch.
            if !allow_cloud(){return Err(Failure::Cancelled);}
            start_stream_completion(p,&key,&plan.messages,plan.max_tokens,events).map(Some)
        },&mut |provider,model|source(&format!("{} · {}",provider.name(),model)),&mut measured_emit)?;
        self.attempt_ms.store(started.elapsed().as_millis().min(u128::from(u64::MAX-1)) as u64,Ordering::Release);
        if !allow_cloud(){return Err("Cloud reply scope changed.".into());}
        if let Ok(mut route)=self.last_route.lock(){
            *route=if let Some((provider,_,_))=result.as_ref(){provider.name().into()}else{
                let eligible=settings.ordered();
                let reasons=eligible.iter().map(|p|format!("{}: {}",p.provider.name(),if missing.contains(&p.provider){"no saved key"}else{self.router.state(p.provider)})).collect::<Vec<_>>().join("; ");
                if reasons.is_empty(){"Local fallback · no eligible cloud provider".into()}else{format!("Local fallback · {reasons}")}
            };
        }
        Ok(result.map(|(provider,model,text)|(format!("{} · {}",provider.name(),model),text)))
    }
    pub(crate) fn reply(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool)->Result<Option<(String,String)>,String>{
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
        assert_eq!(DialogAction::parse("/cloud-dialog/enable/groq"),Some(DialogAction::Enable(Provider::Groq)));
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
    #[test]fn disabling_provider_keeps_key_binding_and_never_switches_fixed_route_to_others(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("cloud-providers.json");let store=CloudService::new(path);
        let mut settings=store.current().unwrap();settings.cloud_automatic=true;settings.preferred_provider=Some(Provider::Groq);
        let provider=settings.providers.iter_mut().find(|p|p.provider==Provider::Groq).unwrap();provider.enabled=true;provider.free_account_confirmed=true;
        let key_slot=provider.key_slot().unwrap();let model=provider.model.clone();store.persist(settings).unwrap();
        assert!(store.run_dialog(DialogAction::Disable(Provider::Groq),0).is_ok());
        let disabled=store.current().unwrap();assert!(!disabled.cloud_automatic);assert!(disabled.preferred_provider.is_none());
        let provider=disabled.providers.iter().find(|p|p.provider==Provider::Groq).unwrap();assert!(!provider.enabled);assert!(provider.free_account_confirmed);assert_eq!(provider.key_slot().unwrap(),key_slot);assert_eq!(provider.model,model);
    }
    #[test]fn approved_free_mode_can_switch_without_native_confirmation(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("cloud-providers.json");let store=CloudService::new(path);
        let mut settings=store.current().unwrap();settings.cloud_automatic=true;settings.cloud_mode_approved=true;
        let p=settings.providers.iter_mut().find(|p|p.provider==Provider::Groq).unwrap();p.enabled=true;p.free_account_confirmed=true;store.persist(settings).unwrap();
        assert!(store.run_dialog(DialogAction::Local,0).is_ok());let mut back=store.current().unwrap();assert!(back.cloud_mode_approved);back.cloud_automatic=true;
        // On this test platform native confirmation fails, so a successful
        // write proves the already approved scope is not re-prompted.
        assert!(store.save(back,0).is_ok());assert!(store.current().unwrap().cloud_mode_approved);
        assert!(DialogAction::parse("/cloud-dialog/select/groq").is_none());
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
