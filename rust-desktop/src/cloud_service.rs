//! Cloud routing is opt-in. Non-secret preferences persist locally; the
//! credentials are stored by Windows, never serialized or returned to JS.
use soulbot_core::{ChatMessage,cloud::{CloudRouter,CloudSettings,Provider,ProviderConfig,Failure,RaceLimits,start_stream_completion},voice_reply::{self,ReplyPurpose}};
use serde::Serialize;
use crate::chatgpt_service::{PlanService,PlanView,PlanAction};
use std::{path::PathBuf,sync::{Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::Instant};

pub(crate) struct CloudService{
    path:PathBuf,settings:Mutex<CloudSettings>,router:CloudRouter,last_route:Mutex<String>,first_text_ms:AtomicU64,attempt_ms:AtomicU64,dialog_busy:AtomicBool,chatgpt:PlanService,routing_revision:AtomicU64,
}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct CloudState {settings:CloudSettings,providers:Vec<ProviderView>,chatgpt_plan:PlanView,last_route:String,first_text_ms:Option<u64>,attempt_ms:Option<u64>}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
struct ProviderView{provider:Provider,name:&'static str,portal:&'static str,has_key:bool,status:&'static str,free_model:bool,verified_plan:&'static str}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(crate) enum DialogAction{Refresh,Local,Automatic,FreeOnly,PotentiallyPaid,Enable(Provider),Disable(Provider),Forget(Provider),Verify(Provider),ChatGpt(PlanAction),MoveUp(Provider),MoveDown(Provider)}
impl DialogAction{
    pub(crate) fn parse(path:&str)->Option<Self>{
        let path=path.strip_prefix("/cloud-dialog/")?;
        if let Some(action)=PlanAction::parse(path){return Some(Self::ChatGpt(action));}
        if path=="refresh"{return Some(Self::Refresh);}
        if path=="local"{return Some(Self::Local);}
        if path=="automatic"{return Some(Self::Automatic);}
        if path=="free-only"{return Some(Self::FreeOnly);}
        if path=="potentially-paid"{return Some(Self::PotentiallyPaid);}
        let (verb,id)=path.split_once('/')?;
        let p=Provider::all().into_iter().find(|p|p.id()==id)?;
        Some(match verb{
            "move-up"=>Self::MoveUp(p),"move-down"=>Self::MoveDown(p),"disable"=>Self::Disable(p),
            "enable" if p!=Provider::ChatGptPlan=>Self::Enable(p),
            "forget" if p!=Provider::ChatGptPlan=>Self::Forget(p),
            "verify" if p!=Provider::ChatGptPlan=>Self::Verify(p),_=>return None})
    }
}
struct DialogGuard<'a>(&'a AtomicBool);
impl Drop for DialogGuard<'_>{fn drop(&mut self){self.0.store(false,Ordering::Release);}}
impl CloudService{
    pub(crate) fn new(path:PathBuf)->Self{
        let mut settings=std::fs::read(&path).ok().filter(|v|v.len()<=16*1024).and_then(|v|serde_json::from_slice::<CloudSettings>(&v).ok()).map(|mut s|{s.migrate_legacy();s}).filter(|s|s.validate().is_ok()).unwrap_or_default();
        // Migrate the already-authorized automatic free route from the
        // previous UI. Its initial activation or provider save required
        // native approval and a real saved credential. Never infer paid approval.
        if settings.cloud_automatic&&settings.preferred_provider.is_none()&&settings.free_only&&settings.ordered().iter().any(|p|p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok())){
            settings.cloud_mode_approved=true;
        }
        // Old fixed-provider configurations must not silently expand to
        // other providers. Legacy ChatGPT-only mode remains usable until
        // the owner explicitly activates the full Automatic ranking.
        if settings.preferred_provider.is_some()&&settings.preferred_provider!=Some(Provider::ChatGptPlan){settings.preferred_provider=None;settings.cloud_automatic=false;settings.cloud_mode_approved=false;}
        let chatgpt=PlanService::new(path.with_file_name("chatgpt-plan.dat"));
        if settings.preferred_provider==Some(Provider::ChatGptPlan)&&!settings.providers.iter().any(|p|p.enabled&&p.provider==Provider::ChatGptPlan&&chatgpt.selected_model().as_deref()==Some(&p.model)){settings.preferred_provider=None;settings.cloud_automatic=false;}
        Self{path,settings:Mutex::new(settings),router:CloudRouter::default(),last_route:Mutex::new("Local".into()),first_text_ms:AtomicU64::new(u64::MAX),attempt_ms:AtomicU64::new(u64::MAX),dialog_busy:AtomicBool::new(false),chatgpt,routing_revision:AtomicU64::new(0)}
    }
    pub(crate) fn current(&self)->Result<CloudSettings,String>{self.settings.lock().map(|s|s.clone()).map_err(|_|"Cloud settings are unavailable.".into())}
    pub(crate) fn snapshot(&self)->Result<CloudState,String>{
        let settings=self.current()?;
        let providers=settings.providers.iter().filter(|p|p.provider!=Provider::ChatGptPlan).map(|p|{
            let key=p.key_slot().ok().and_then(|slot|native::read(&slot).ok());
            ProviderView{provider:p.provider,name:p.provider.name(),portal:p.provider.dev_url(),
                has_key:key.is_some(),status:self.router.state(p.provider),free_model:p.free_model(),
                verified_plan:if p.provider==Provider::OpenRouter&&p.free_model(){"Zero-priced model selected; account plan not verified"}else{"Account plan not verified"}}
        }).collect();
        let mut chatgpt_plan=self.chatgpt.view();chatgpt_plan.routing_status=self.router.state(Provider::ChatGptPlan).into();
        Ok(CloudState{settings,providers,chatgpt_plan,last_route:self.last_route.lock().map(|value|value.clone()).unwrap_or("Local".into()),first_text_ms:match self.first_text_ms.load(Ordering::Acquire){u64::MAX=>None,n=>Some(n)},attempt_ms:match self.attempt_ms.load(Ordering::Acquire){u64::MAX=>None,n=>Some(n)}})
    }
    fn save(&self,mut settings:CloudSettings,owner:usize)->Result<(),String>{
        settings.validate()?;
        let before=self.current()?;
        // Never allow a compromised renderer to silently enable a cloud route
        // or expand a billing/destination scope. A native protected confirmation
        // precedes consequential preference changes.
        let expanded=settings.providers.iter().filter(|p|p.provider!=Provider::ChatGptPlan).any(|p|before.providers.iter().find(|old|old.provider==p.provider).is_none_or(|old|
            (p.enabled&&!old.enabled)||(p.enabled&&(p.model!=old.model||p.account_or_endpoint!=old.account_or_endpoint))||
            (p.allow_paid&&!old.allow_paid)||(p.free_account_confirmed&&!old.free_account_confirmed)));
        let paid_route=settings.cloud_automatic&&!settings.free_only&&settings.ordered().iter().any(|p|p.allow_paid&&!p.free_model()&&p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
        let needs_cloud=settings.cloud_automatic&&(!before.cloud_mode_approved||
            (before.preferred_provider.is_some()&&settings.preferred_provider.is_none()));
        let needs_paid=paid_route&&!before.paid_mode_approved;
        if needs_cloud||needs_paid||expanded{
            native::approve(owner,"Cloud settings", "Cloud Automatic sends permitted Talk/Discord text and relevant context to enabled providers in priority order, one at a time. ChatGPT plan is restricted to your personal foreground desktop requests; Discord uses other authorized providers. ChatGPT uses your plan limits and optional credits only as allowed in ChatGPT settings. Verify free API tiers and disable auto-recharge in API accounts. Potentially paid or custom API models require their own approval and Free API models only must be disabled. Save these settings?")?;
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
        let mut old=self.settings.lock().map_err(|_|"Cloud settings are unavailable.")?;
        // Any route change fences stale in-flight requests (including Discord)
        // so an old provider order, credential binding or plan scope cannot
        // dispatch a later cloud fallback after settings have changed.
        self.routing_revision.fetch_add(1,Ordering::AcqRel);
        *old=settings;
        self.router.clear();Ok(())
    }
    fn configuration(&self,provider:Provider)->Result<ProviderConfig,String>{
        if provider==Provider::ChatGptPlan{return Err("Use the ChatGPT sign-in card, not provider API keys.".into());}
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
            DialogAction::ChatGpt(action)=>return self.chatgpt_dialog(action,settings,owner),
            DialogAction::Local=>{settings.cloud_automatic=false;settings.preferred_provider=None;self.persist(settings)?;if let Ok(mut route)=self.last_route.lock(){*route="Local".into();}Ok("Local only.".into())},
            DialogAction::Automatic=>{
                settings.activate_automatic();
                let has_route=settings.ordered().iter().any(|p|self.route_ready(p));
                if !has_route{
                    // No configured credential can leave the machine; subsequent
                    // enabling a provider in cloud mode requires native consent.
                    self.persist(settings)?;return Ok("Cloud Automatic selected; no eligible configured provider yet, using local fallback.".into());
                }
                self.save(settings,owner)?;Ok("Cloud Automatic selected. Providers follow the saved priority order; local fallback remains available.".into())},
            DialogAction::MoveUp(provider)|DialogAction::MoveDown(provider)=>{
                if !settings.move_provider(provider,action==DialogAction::MoveUp(provider)){return Ok("Provider is already at that end of the list.".into());}
                self.persist(settings)?;Ok("Provider priority saved.".into())
            },
            DialogAction::FreeOnly=>{settings.free_only=true;settings.paid_mode_approved=false;self.persist(settings)?;Ok("Free models only.".into())},
            DialogAction::PotentiallyPaid=>{
                settings.free_only=false;
                let paid_route=settings.cloud_automatic&&settings.ordered().iter().any(|p|p.allow_paid&&!p.free_model()&&p.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok()));
                // No possible paid request is introduced by this preference
                // alone. A real paid route still needs owner confirmation.
                if paid_route{self.save(settings,owner)?;}else{self.persist(settings)?;}
                Ok("Potentially billed models require separate provider approval.".into())},
            DialogAction::Enable(provider)=>{
                if provider==Provider::ChatGptPlan{return Err("Use the ChatGPT sign-in card.".into());}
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
                self.persist(settings)?;
                Ok(if provider==Provider::ChatGptPlan{"ChatGPT plan disabled; saved connection preserved."}else{"Provider disabled; key preserved."}.into())},
            DialogAction::Forget(provider)=>{self.forget_key(provider,owner)?;settings.providers.iter_mut().find(|p|p.provider==provider).ok_or("Unknown provider.")?.enabled=false;if settings.preferred_provider==Some(provider){settings.preferred_provider=None;settings.cloud_automatic=false;}self.persist(settings)?;Ok("Provider key removed.".into())},
            DialogAction::Verify(provider)=>{
                native::approve(owner,"Read-only quota check","Query the selected provider for key quota metadata? This sends only authentication to that provider, not a model prompt or memories.")?;
                let quota=self.verify_key(provider)?;
                let tier=match quota.is_free_tier{Some(true)=>"Free key quota",Some(false)=>"Account is not on free quota",None=>"Account plan not reported"};
                Ok(format!("OpenRouter: {tier}; remaining key limit: {}",quota.limit_remaining.map(|n|format!("${n:.2}")).unwrap_or("not reported".into())))
            }
        }
    }
    fn route_ready(&self,config:&ProviderConfig)->bool{
        if config.provider==Provider::ChatGptPlan{self.chatgpt.selected_model().as_deref()==Some(config.model.as_str())}
        else{config.key_slot().ok().is_some_and(|slot|native::read(&slot).is_ok())}
    }
    fn chatgpt_dialog(&self,action:PlanAction,mut settings:CloudSettings,owner:usize)->Result<String,String>{
        match action{
            PlanAction::ManageUsage|PlanAction::ManageConnection|PlanAction::WelcomeDismiss=>return self.chatgpt.run(action),
            PlanAction::UsePlan=>{
                let model=self.chatgpt.selected_model().ok_or("Connect ChatGPT and choose an available model first.")?;
                let p=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).ok_or("ChatGPT provider is unavailable.")?;
                if p.enabled&&p.model==model{
                    // Explicit retry of an already authorized plan refuses no
                    // usage scope and never silently switches to another mode.
                    self.router.clear_provider(Provider::ChatGptPlan);
                    return Ok("ChatGPT plan is ready to retry in the configured provider order.".into());
                }
                native::approve(owner,"Enable ChatGPT plan provider","When Cloud Automatic is active, Soulbot may send your personal foreground desktop Talk requests and context to OpenAI using this signed-in ChatGPT plan. The plan is never used for Discord or autonomous background activity. Usage counts toward your ChatGPT limits and may use credits only if allowed in ChatGPT settings. Manage allowance there. Transcription and speech synthesis stay local. Enable this provider?" )?;
                p.enabled=true;p.model=model;p.allow_paid=false;p.free_account_confirmed=false;p.account_or_endpoint.clear();
                // Enable only this connection. The global Local/Automatic mode
                // and all other providers' approval and priority remain intact.
                if settings.cloud_automatic&&settings.preferred_provider.is_none(){self.save(settings,owner)?;}else{self.persist(settings)?;}
                Ok("ChatGPT plan enabled. Cloud Automatic follows its saved position; Local Only still stays local.".into())
            },
            _=>{
                if action!=PlanAction::RefreshModels{
                    native::approve(owner,"ChatGPT account", "Soulbot uses the official ChatGPT sign-in in your system browser. It locally stores the account name/email, model choices and Windows-protected authentication tokens; no API key or password is requested. Only enabled personal foreground desktop requests send transcribed text and relevant authorized memory to OpenAI, never Discord or raw audio. Optional local transcript and memory storage can be managed or deleted in History and Memory. Sign out or revoke access in ChatGPT settings. Continue with the selected account or model?")?;
                    // Authorizing account A/model X must never automatically
                    // authorize account B/model Y. Disable only this route.
                    if let Some(p)=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan){p.enabled=false;}
                    if settings.preferred_provider==Some(Provider::ChatGptPlan){settings.cloud_automatic=false;settings.preferred_provider=None;}
                    self.persist(settings)?;
                    self.chatgpt.run(action)
                }else{
                    // A read-only catalog refresh normally preserves the model;
                    // a vanished model must not silently select a replacement.
                    let result=self.chatgpt.run(action);
                    let selected=self.chatgpt.selected_model();
                    if settings.providers.iter().any(|p|p.provider==Provider::ChatGptPlan&&p.enabled&&selected.as_deref()!=Some(p.model.as_str())){
                        if let Some(p)=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan){p.enabled=false;}
                        if settings.preferred_provider==Some(Provider::ChatGptPlan){settings.cloud_automatic=false;settings.preferred_provider=None;}
                        self.persist(settings)?;
                    }else if result.is_ok(){self.router.clear_provider(Provider::ChatGptPlan);}
                    result
                }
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
        if prior.priority!=config.priority{settings.priority_order_customized=true;}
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
        self.stream_personal_scoped(messages,request,cancel,&||true,&mut |_|{},emit)
    }
    /// A shared/Discord turn is never allowed to use the desktop user's ChatGPT
    /// subscription. The other explicitly authorized cloud routes remain available.
    pub(crate) fn stream_scoped(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,allow_cloud:&dyn Fn()->bool,source:&mut dyn FnMut(&str),emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(String,String)>,String>{
        self.route_scoped(messages,request,cancel,allow_cloud,false,source,emit)
    }
    /// Called only from the owner's foreground desktop Talk runtime. Do not
    /// infer subscription ownership from speech, visible names, or room data.
    pub(crate) fn stream_personal_scoped(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,allow_cloud:&dyn Fn()->bool,source:&mut dyn FnMut(&str),emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(String,String)>,String>{
        self.route_scoped(messages,request,cancel,allow_cloud,true,source,emit)
    }
    fn route_scoped(&self,messages:&[ChatMessage],request:&str,cancel:&AtomicBool,allow_cloud:&dyn Fn()->bool,personal_desktop:bool,source:&mut dyn FnMut(&str),emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(String,String)>,String>{
        let revision=self.routing_revision.load(Ordering::Acquire);let settings=self.current()?;

        let scope_valid=||allow_cloud()&&self.routing_revision.load(Ordering::Acquire)==revision;
        self.first_text_ms.store(u64::MAX,Ordering::Release);self.attempt_ms.store(u64::MAX,Ordering::Release);
        if !settings.cloud_automatic||!scope_valid(){if let Ok(mut route)=self.last_route.lock(){*route="Local".into();}return Ok(None);}
        let mut plan=voice_reply::voice_reply_plan(messages,request);
        if !matches!(plan.purpose,ReplyPurpose::Opening|ReplyPurpose::Conversation|ReplyPurpose::GroupDecision){return Ok(None);}
        if plan.purpose!=ReplyPurpose::GroupDecision{crate::clock_context::add_clock(&mut plan.messages);}
        let allow_plan=personal_desktop&&matches!(plan.purpose,ReplyPurpose::Conversation);
        let plan_active=allow_plan&&settings.ordered().iter().any(|p|p.provider==Provider::ChatGptPlan);
        let started=Instant::now();let mut missing=Vec::new();
        let mut measured_emit=|part:&str|{if !scope_valid(){return Err("Cloud reply scope changed.".into());}let elapsed=started.elapsed().as_millis().min(u128::from(u64::MAX-1)) as u64;let _=self.first_text_ms.compare_exchange(u64::MAX,elapsed,Ordering::AcqRel,Ordering::Acquire);emit(part)};
        // Each configured fallback receives its own meaningful first-text
        // opportunity. Preserve a bounded global delay (10 providers max).
        let mut limits=RaceLimits::default();
        limits.total_before_speech=limits.total_before_speech.max((limits.first_text+std::time::Duration::from_millis(300)).saturating_mul(settings.ordered().len() as u32));
        let result=self.router.route_stream_with_source(&settings,limits,cancel,|p,events|{
            if !scope_valid(){return Err(Failure::Cancelled);}
            if p.provider==Provider::ChatGptPlan{
                if !allow_plan{return Ok(None);}
                let key=self.chatgpt.token(&p.model).map_err(|e|if e.contains("usage unavailable")||e.contains("usage limit"){Failure::Quota}else if e.contains("Reconnect")||e.contains("authorization")||e.contains("Connect ChatGPT"){Failure::Auth}else{Failure::Unavailable})?;
                if !scope_valid(){return Err(Failure::Cancelled);}
                return start_stream_completion(p,&key,&plan.messages,plan.max_tokens,events).map(Some);
            }
            // The plan's opt-in never authorizes other API accounts. Require
            // general cloud consent and, for metered APIs, the independent
            // paid-mode consent before dispatching even a fallback request.
            if !settings.cloud_mode_approved||(!p.free_model()&&(!p.allow_paid||settings.free_only||!settings.paid_mode_approved)){return Ok(None);}
            let slot=p.key_slot().map_err(|_|Failure::Unavailable)?;
            let Ok(key)=native::read(&slot)else{missing.push(p.provider);return Ok(None);};
            // Recheck the live authorization immediately before dispatch.
            if !scope_valid(){return Err(Failure::Cancelled);}
            start_stream_completion(p,&key,&plan.messages,plan.max_tokens,events).map(Some)
        },&mut |provider,model|source(&format!("{} · {}",provider.name(),model)),&mut measured_emit);
        self.attempt_ms.store(started.elapsed().as_millis().min(u128::from(u64::MAX-1)) as u64,Ordering::Release);
        if result.is_err(){if let Ok(mut last)=self.last_route.lock(){*last=if plan_active&&self.router.state(Provider::ChatGptPlan)!="available to try"{format!("ChatGPT plan · {}",self.router.state(Provider::ChatGptPlan))}else{"Cloud reply interrupted".into()};}}let result=result?;
        if !scope_valid(){return Err("Cloud reply scope changed.".into());}
        if let Ok(mut route)=self.last_route.lock(){
            *route=if let Some((provider,_,_))=result.as_ref(){provider.name().into()}else{
                let eligible=settings.ordered();
                let reasons=eligible.iter().map(|p|format!("{}: {}",p.provider.name(),if p.provider==Provider::ChatGptPlan&&!allow_plan{"desktop personal requests only"}else if missing.contains(&p.provider){"no saved key"}else{self.router.state(p.provider)})).collect::<Vec<_>>().join("; ");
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
        assert_eq!(DialogAction::parse("/cloud-dialog/move-up/chatGptPlan"),Some(DialogAction::MoveUp(Provider::ChatGptPlan)));
        assert_eq!(DialogAction::parse("/cloud-dialog/move-down/groq"),Some(DialogAction::MoveDown(Provider::Groq)));
        assert_eq!(DialogAction::parse("/cloud-dialog/disable/chatGptPlan"),Some(DialogAction::Disable(Provider::ChatGptPlan)));
        for action in ["enable","verify","forget"]{assert!(DialogAction::parse(&format!("/cloud-dialog/{action}/chatGptPlan")).is_none());}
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
    #[test]fn native_move_actions_persist_plan_rank_without_enabling_or_changing_credentials(){
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("cloud-providers.json");let store=CloudService::new(path.clone());
        let before=store.current().unwrap();let previous=before.providers.iter().find(|p|p.provider==Provider::ChatGptPlan).unwrap();
        assert!(!previous.enabled);assert_eq!(previous.priority,10);
        assert!(store.run_dialog(DialogAction::MoveUp(Provider::ChatGptPlan),0).is_ok());
        let reloaded=CloudService::new(path).current().unwrap();
        assert!(reloaded.priority_order_customized);assert!(!reloaded.cloud_automatic);
        let plan=reloaded.providers.iter().find(|p|p.provider==Provider::ChatGptPlan).unwrap();
        assert_eq!(plan.priority,9);assert!(!plan.enabled);assert!(!plan.allow_paid);assert!(plan.model.is_empty());
        assert_eq!(reloaded.providers.iter().find(|p|p.provider==Provider::Custom).unwrap().priority,10);
        assert!(reloaded.providers.iter().all(|p|!p.enabled));assert!(!reloaded.cloud_mode_approved);
    }
    #[test]fn shared_turns_and_automatic_opening_never_attempt_chatgpt_plan(){
        let dir=tempfile::tempdir().unwrap();let store=CloudService::new(dir.path().join("cloud-providers.json"));let mut settings=store.current().unwrap();
        settings.cloud_automatic=true;settings.cloud_mode_approved=true;
        let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();
        store.persist(settings).unwrap();
        let cancel=AtomicBool::new(false);let mut emitted=false;
        let conversation=vec![ChatMessage{role:"system",content:"You are a helpful assistant.".into()},ChatMessage{role:"user",content:"Hello, can you help?".into()}];
        assert!(store.stream_scoped(&conversation,"Hello, can you help?",&cancel,&||true,&mut |_|{},&mut |_|{emitted=true;Ok(())}).unwrap().is_none());
        assert!(store.last_route.lock().unwrap().contains("desktop personal requests only"));
        assert_eq!(store.router.state(Provider::ChatGptPlan),"available to try");assert!(!emitted);
        let opening=voice_reply::opening_messages("Companion","Italian",false,false);
        assert!(store.stream_personal_scoped(&opening,"",&cancel,&||true,&mut |_|{},&mut |_|Ok(())).unwrap().is_none());
        let decision=vec![ChatMessage{role:"system",content:"You are a silent conversational turn-taking classifier. Output exactly 0 or 1.".into()},ChatMessage{role:"user",content:"Hello.".into()}];
        assert!(store.stream_personal_scoped(&decision,"Hello.",&cancel,&||true,&mut |_|{},&mut |_|Ok(())).unwrap().is_none());
        assert_eq!(store.router.state(Provider::ChatGptPlan),"available to try");
    }
    #[test]fn disabling_plan_in_automatic_preserves_other_provider_and_mode(){
        let dir=tempfile::tempdir().unwrap();let store=CloudService::new(dir.path().join("cloud-providers.json"));let mut settings=store.current().unwrap();
        settings.cloud_automatic=true;settings.cloud_mode_approved=true;
        let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();
        let other=settings.providers.iter_mut().find(|p|p.provider==Provider::Groq).unwrap();other.enabled=true;other.free_account_confirmed=true;
        store.persist(settings).unwrap();assert!(store.run_dialog(DialogAction::Disable(Provider::ChatGptPlan),0).is_ok());
        let after=store.current().unwrap();assert!(after.cloud_automatic&&after.cloud_mode_approved);assert!(after.preferred_provider.is_none());
        assert!(!after.providers.iter().find(|p|p.provider==Provider::ChatGptPlan).unwrap().enabled);
        assert!(after.providers.iter().find(|p|p.provider==Provider::Groq).unwrap().enabled);
    }
    #[test]fn malformed_metadata_fails_closed_to_local(){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("cloud-providers.json");
        std::fs::write(&path,"{\"cloudAutomatic\":true,\"freeOnly\":false,\"providers\":[]}").unwrap();
        let store=CloudService::new(path);
        assert!(!store.current().unwrap().cloud_automatic);
    }
}
