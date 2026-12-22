//! Cloud routing is opt-in. Non-secret preferences persist locally; the
//! credentials are stored by Windows, never serialized or returned to JS.
use soulbot_core::{ChatMessage,cloud::{CloudRouter,CloudSettings,Provider,ProviderConfig,Failure,stream_completion},voice_reply::{self,ReplyPurpose}};
use serde::Serialize;
use std::{path::PathBuf,sync::{Mutex,atomic::{AtomicBool,Ordering}}};

pub(crate) struct CloudService{
    path:PathBuf,settings:Mutex<CloudSettings>,router:CloudRouter,last_route:Mutex<&'static str>,dialog_busy:AtomicBool,
}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct CloudState {settings:CloudSettings,providers:Vec<ProviderView>,last_route:&'static str}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
struct ProviderView{provider:Provider,name:&'static str,portal:&'static str,has_key:bool,status:&'static str,free_model:bool,verified_plan:&'static str}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum DialogAction{Refresh,Local,Automatic,Select(Provider),FreeOnly,PotentiallyPaid,Configure(Provider),Disable(Provider),Forget(Provider),Verify(Provider)}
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
        Some(match verb{"select"=>Self::Select(p),"configure"=>Self::Configure(p),"disable"=>Self::Disable(p),"forget"=>Self::Forget(p),"verify"=>Self::Verify(p),_=>return None})
    }
}
struct DialogGuard<'a>(&'a AtomicBool);
impl Drop for DialogGuard<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl CloudService{
    pub(crate) fn new(path:PathBuf)->Self{
        let settings=std::fs::read(&path).ok().filter(|v|v.len()<=16*1024).and_then(|v|serde_json::from_slice::<CloudSettings>(&v).ok()).filter(|s|s.validate().is_ok()).unwrap_or_default();
        Self{path,settings:Mutex::new(settings),router:CloudRouter::default(),last_route:Mutex::new("Local"),dialog_busy:AtomicBool::new(false)}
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
        Ok(CloudState{settings,providers,last_route:self.last_route.lock().map(|value|*value).unwrap_or("Local")})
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
            native::approve(owner,"Cloud settings", "Cloud Automatic shares your Talk transcript and relevant memory with the enabled providers. Verify any free tier and disable auto-recharge in those accounts. Potentially paid or custom models may incur charges only when specifically enabled outside Free models only. Save these settings?")?;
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
                if !settings.ordered().iter().any(|p|p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok())){return Err("Configure an eligible provider and save its API key first.".into());}
                self.save(settings,owner)?;Ok("AI mode selected; local fallback remains available.".into())},
            DialogAction::FreeOnly=>{settings.free_only=true;self.persist(settings)?;Ok("Free models only.".into())},
            DialogAction::PotentiallyPaid=>{settings.free_only=false;self.save(settings,owner)?;Ok("Potentially billed models require separate provider approval.".into())},
            DialogAction::Configure(provider)=>{
                let old=self.configuration(provider)?;
                let saved=native::prompt_provider(owner,&old)?;
                let Some((mut config,key))=saved else{return Ok("Provider setup cancelled.".into());};
                config.valid()?;
                config.enabled=true;
                if config.free_model(){
                    native::approve(owner,"Confirm free provider account",&format!("Provider: {}\nModel: {}\nEndpoint: {}\nPriority: {}\nOnly continue if this account is free or strictly zero-spend, and auto-recharge is disabled. Plan may not be verifiable. Save the key and enable this provider?",config.provider.name(),config.model,config.endpoint()?.host_str().unwrap_or("provider"),config.priority))?;
                    config.free_account_confirmed=true;config.allow_paid=false;
                }else{
                    native::approve(owner,"Potentially billed provider",&format!("Provider: {}\nModel: {}\nEndpoint: {}\nPriority: {}\nThis model is not verified free. Requests may incur charges if Free models only is disabled. Save key and allow this provider?",config.provider.name(),config.model,config.endpoint()?.host_str().unwrap_or("provider"),config.priority))?;
                    config.allow_paid=true;config.free_account_confirmed=false;
                }
                let slot=config.key_slot()?;
                *settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?=config;
                // The user just approved this exact destination/model/billing scope in native UI.
                native::store(&slot,&key)?;
                self.persist(settings)?;self.router.clear();
                Ok("Provider enabled. Key saved in Windows Credential Manager.".into())
            }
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
        if !settings.cloud_automatic{if let Ok(mut route)=self.last_route.lock(){*route="Local";}return Ok(None);}
        let mut plan=voice_reply::voice_reply_plan(messages,request);
        if !matches!(plan.purpose,ReplyPurpose::Opening|ReplyPurpose::Conversation){return Ok(None);}
        crate::clock_context::add_clock(&mut plan.messages);
        self.router.route(&settings,cancel,|p|{
            let slot=p.key_slot().map_err(|_|Failure::Unavailable)?;
            let Ok(key)=native::read(&slot)else{return Ok(None);};
            stream_completion(p,&key,&plan.messages,plan.max_tokens,cancel,emit).map(Some)
        }).map(|result|{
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
    use std::{mem::size_of,ptr,slice,str};
    use zeroize::{Zeroize,Zeroizing};
    use windows_sys::Win32::{
        UI::WindowsAndMessaging::{MessageBoxW,MB_OKCANCEL,MB_ICONWARNING,MB_DEFBUTTON2,IDOK,IDCANCEL,DialogBoxIndirectParamW,DLGTEMPLATE,GetWindowLongPtrW,SetWindowLongPtrW,GetDlgItemTextW,SetDlgItemTextW,SendDlgItemMessageW,EndDialog,GWLP_USERDATA,GWLP_HINSTANCE,WM_INITDIALOG,WM_COMMAND,WM_CLOSE},
        Foundation::{GetLastError,ERROR_NOT_FOUND,HWND},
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
    // A native app-owned password edit (not the OS login prompt) supports
    // normal paste. Neither keys nor field values are sent to the webview.
    const CONFIG_ID:i32=1001;const KEY_ID:i32=1002;const EM_LIMITTEXT:u32=197;
    struct NativeFields{config:Vec<u16>,password:Zeroizing<Vec<u16>>}
    unsafe extern "system" fn provider_proc(hwnd:HWND,msg:u32,wparam:usize,lparam:isize)->isize{
        match msg{
            WM_INITDIALOG=>{
                let fields=unsafe{&mut *(lparam as *mut NativeFields)};
                unsafe{SetWindowLongPtrW(hwnd,GWLP_USERDATA,lparam);SetDlgItemTextW(hwnd,CONFIG_ID,fields.config.as_ptr());SendDlgItemMessageW(hwnd,CONFIG_ID,EM_LIMITTEXT,1024,0);SendDlgItemMessageW(hwnd,KEY_ID,EM_LIMITTEXT,1024,0);}
                1
            },
            WM_COMMAND=>{
                let id=(wparam&0xffff) as i32;
                if id==IDOK||id==IDCANCEL{
                    if id==IDOK{
                        let ptr=unsafe{GetWindowLongPtrW(hwnd,GWLP_USERDATA)} as *mut NativeFields;
                        if ptr.is_null(){unsafe{EndDialog(hwnd,IDCANCEL as isize);};return 1;}
                        let fields=unsafe{&mut *ptr};
                        unsafe{GetDlgItemTextW(hwnd,CONFIG_ID,fields.config.as_mut_ptr(),fields.config.len() as i32);GetDlgItemTextW(hwnd,KEY_ID,fields.password.as_mut_ptr(),fields.password.len() as i32);}
                    }
                    unsafe{SetDlgItemTextW(hwnd,KEY_ID,[0_u16].as_ptr());EndDialog(hwnd,id as isize);};return 1;
                }0
            },
            WM_CLOSE=>{unsafe{SetDlgItemTextW(hwnd,KEY_ID,[0_u16].as_ptr());EndDialog(hwnd,IDCANCEL as isize);};1},
            _=>0
        }
    }
    fn provider_template(caption:&str,label:&str)->Vec<u32>{
        // Standard DLGTEMPLATE/DLGITEMTEMPLATE resources, DWORD-aligned.
        fn d(e:&mut Vec<u16>,value:u32){e.extend([value as u16,(value>>16)as u16]);}
        fn w(e:&mut Vec<u16>,value:&str){e.extend(value.encode_utf16());e.push(0);}
        fn item(e:&mut Vec<u16>,style:u32,rect:[u16;4],id:u16,class:u16,title:&str){
            if e.len()%2!=0{e.push(0);}d(e,style);d(e,0);e.extend(rect);e.push(id);e.extend([0xffff,class]);w(e,title);e.push(0);
        }
        const CHILD_VISIBLE:u32=0x50000000; const TAB:u32=0x00010000; const BORDER:u32=0x00800000;
        let mut e=Vec::new();d(&mut e,0x80C800C0);d(&mut e,0);e.push(6);e.extend([0,0,320,131]);e.extend([0,0]);w(&mut e,caption);e.push(9);w(&mut e,"Segoe UI");
        item(&mut e,CHILD_VISIBLE,[9,8,302,18],0xffff,0x82,label);
        item(&mut e,CHILD_VISIBLE|TAB|BORDER|0x80,[9,27,302,14],CONFIG_ID as u16,0x81,"");
        item(&mut e,CHILD_VISIBLE,[9,47,302,12],0xffff,0x82,"API key (paste with Ctrl+V; stays on this PC)");
        item(&mut e,CHILD_VISIBLE|TAB|BORDER|0x80|0x20,[9,61,302,14],KEY_ID as u16,0x81,"");
        item(&mut e,CHILD_VISIBLE|TAB|1,[202,104,50,16],IDOK as u16,0x80,"Continue");
        item(&mut e,CHILD_VISIBLE|TAB,[260,104,50,16],IDCANCEL as u16,0x80,"Cancel");
        if e.len()%2!=0{e.push(0);}e.chunks_exact(2).map(|p|u32::from(p[0])|(u32::from(p[1])<<16)).collect()
    }
    pub(super) fn prompt_provider(owner:usize,old:&soulbot_core::cloud::ProviderConfig)->Result<Option<(soulbot_core::cloud::ProviderConfig,Zeroizing<String>)>,String>{
        use soulbot_core::cloud::Provider;
        if owner==0{return Err("Soulbot window unavailable for secure key setup.".into());}
        let extra=matches!(old.provider,Provider::Cloudflare|Provider::Custom);
        let label=match old.provider{Provider::Cloudflare=>"Account ID | Model ID | Priority",Provider::Custom=>"HTTPS chat completions URL | Model ID | Priority",_=>"Model ID | Priority"};
        let values=if extra{format!("{} | {} | {}",old.account_or_endpoint,old.model,old.priority)}else{format!("{} | {}",old.model,old.priority)};
        let mut user=wide(&values);if user.len()>1025{return Err("Provider configuration is too long.".into());}user.resize(1025,0);
        let mut fields=NativeFields{config:user,password:Zeroizing::new(vec![0_u16;1025])};
        let template=provider_template(&format!("Soulbot | {}",old.provider.name()),label);
        let result=unsafe{DialogBoxIndirectParamW(GetWindowLongPtrW(owner as HWND,GWLP_HINSTANCE) as *mut std::ffi::c_void,template.as_ptr().cast::<DLGTEMPLATE>(),owner as HWND,Some(provider_proc),(&mut fields as *mut NativeFields) as isize)};
        if result==IDCANCEL as isize{return Ok(None);}if result!=IDOK as isize{return Err("Native provider dialog could not open.".into());}
        let user=fields.config;let password=fields.password;
        let end=user.iter().position(|&n|n==0).ok_or("Invalid provider configuration.")?;
        let fields=String::from_utf16(&user[..end]).map_err(|_|"Invalid provider configuration.")?;
        let fields=fields.split('|').map(str::trim).collect::<Vec<_>>();
        let mut config=old.clone();
        let (model,priority)=if extra{
            if fields.len()!=3{return Err("Use the displayed account/URL, model, and priority format.".into());}
            config.account_or_endpoint=fields[0].into();(fields[1],fields[2])
        }else{
            if fields.len()!=2{return Err("Use the displayed model and priority format.".into());}
            (fields[0],fields[1])
        };
        config.model=model.into();config.priority=priority.parse().map_err(|_|"Priority must be a number from 0 to 100.")?;
        config.valid()?;
        let end=password.iter().position(|&n|n==0).ok_or("Invalid API key.")?;
        let mut bytes=Zeroizing::new(Vec::with_capacity(end));
        for &n in &password[..end]{bytes.push(u8::try_from(n).map_err(|_|"Invalid API key.")?);}
        let text=str::from_utf8(&bytes).map_err(|_|"Invalid API key.")?;
        if !valid_key(text){return Err("Invalid API key.".into());}
        Ok(Some((config,Zeroizing::new(text.to_owned()))))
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
    pub(super) fn prompt_provider(_:usize,_: &soulbot_core::cloud::ProviderConfig)->Result<Option<(soulbot_core::cloud::ProviderConfig,String)>,String>{Err("Windows Credential Manager unavailable.".into())}
    pub(super) fn store(_: &str,_:&str)->Result<(),String>{Err("Windows Credential Manager unavailable.".into())}
    pub(super) fn remove(_: &str)->Result<(),String>{Err("Windows Credential Manager unavailable.".into())}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn renderer_can_only_request_fixed_native_dialog_actions(){
        assert_eq!(DialogAction::parse("/cloud-dialog/configure/groq"),Some(DialogAction::Configure(Provider::Groq)));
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
        let restored=CloudService::new(path).current().unwrap();assert!(!restored.cloud_automatic&&restored.free_only&&restored.preferred_provider.is_none());
    }
    #[test]fn malformed_metadata_fails_closed_to_local(){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("cloud-providers.json");
        std::fs::write(&path,"{\"cloudAutomatic\":true,\"freeOnly\":false,\"providers\":[]}").unwrap();
        let store=CloudService::new(path);
        assert!(!store.current().unwrap().cloud_automatic);
    }
}
