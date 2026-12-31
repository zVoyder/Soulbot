//! Optional user-configured cloud text inference. Local engines remain the
//! default. Credentials belong to exactly one validated origin and never
//! enter prompts, renderer state, error messages or route metadata.
use crate::ChatMessage;
use reqwest::{blocking::Client,redirect::Policy,Url};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,io::Read,sync::{Mutex,OnceLock,mpsc,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};

#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub enum Provider { Gemini,Groq,Cloudflare,OpenRouter,Cohere,OpenAi,Anthropic,Nvidia,Custom,ChatGptPlan }
impl Provider {
    pub fn all()->[Self;10]{[Self::Gemini,Self::Groq,Self::Cloudflare,Self::OpenRouter,Self::Cohere,Self::OpenAi,Self::Anthropic,Self::Nvidia,Self::Custom,Self::ChatGptPlan]}
    pub fn name(self)->&'static str{match self{Self::Gemini=>"Google Gemini",Self::Groq=>"Groq",Self::Cloudflare=>"Cloudflare Workers AI",Self::OpenRouter=>"OpenRouter",Self::Cohere=>"Cohere (evaluation or paid)",Self::OpenAi=>"OpenAI",Self::Anthropic=>"Anthropic Claude",Self::Nvidia=>"NVIDIA NIM",Self::Custom=>"Custom OpenAI-compatible",Self::ChatGptPlan=>"ChatGPT plan"}}
    pub fn id(self)->&'static str{match self{Self::Gemini=>"gemini",Self::Groq=>"groq",Self::Cloudflare=>"cloudflare",Self::OpenRouter=>"openrouter",Self::Cohere=>"cohere",Self::OpenAi=>"openai",Self::Anthropic=>"anthropic",Self::Nvidia=>"nvidia",Self::Custom=>"custom",Self::ChatGptPlan=>"chatGptPlan"}}
    pub fn dev_url(self)->&'static str{match self{Self::Gemini=>"https://aistudio.google.com/apikey",Self::Groq=>"https://console.groq.com/keys",Self::Cloudflare=>"https://dash.cloudflare.com/",Self::OpenRouter=>"https://openrouter.ai/settings/keys",Self::Cohere=>"https://dashboard.cohere.com/api-keys",Self::OpenAi=>"https://platform.openai.com/api-keys",Self::Anthropic=>"https://platform.claude.com/settings/keys",Self::Nvidia=>"https://build.nvidia.com/",Self::Custom=>"",Self::ChatGptPlan=>"https://chatgpt.com/settings/usage"}}
}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ProviderConfig {
    pub provider:Provider,pub enabled:bool,pub priority:u8,pub model:String,
    // Only the Cloudflare account ID or custom HTTPS completion URL is editable.
    pub account_or_endpoint:String,
    // Explicit user assertion: account is free-only or has a hard spend cap.
    // This is NOT a provider-verified billing state.
    pub free_account_confirmed:bool,
    pub allow_paid:bool,
}
impl ProviderConfig {
    fn default_for(provider:Provider,priority:u8)->Self{
        let model=match provider{Provider::Gemini=>"gemini-3.5-flash-lite",Provider::Groq=>"openai/gpt-oss-120b",Provider::Cloudflare=>"@cf/google/gemma-4-26b-a4b-it",Provider::OpenRouter=>"openrouter/free",Provider::Cohere=>"command-a-plus-05-2026",Provider::OpenAi=>"gpt-4.1-mini",Provider::Anthropic=>"claude-opus-5-6",Provider::Nvidia=>"",Provider::Custom=>"",Provider::ChatGptPlan=>""};
        Self{provider,enabled:false,priority,model:model.into(),account_or_endpoint:String::new(),free_account_confirmed:false,allow_paid:false}
    }
    pub fn endpoint(&self)->Result<Url,String>{
        let url=match self.provider{
            Provider::Gemini=>"https://generativelanguage.googleapis.com/v1beta/openai/chat/completions".to_owned(),
            Provider::Groq=>"https://api.groq.com/openai/v1/chat/completions".to_owned(),
            Provider::Cloudflare=>{
                let id=self.account_or_endpoint.trim();
                if id.len()!=32||!id.bytes().all(|b|b.is_ascii_hexdigit()){return Err("Cloudflare requires the 32-character account ID.".into());}
                format!("https://api.cloudflare.com/client/v4/accounts/{id}/ai/v1/chat/completions")
            },
            Provider::OpenRouter=>"https://openrouter.ai/api/v1/chat/completions".into(),
            Provider::Cohere=>"https://api.cohere.com/v2/chat".into(),
            Provider::Anthropic=>"https://api.anthropic.com/v1/messages".into(),
            Provider::OpenAi=>"https://api.openai.com/v1/chat/completions".into(),
            Provider::Nvidia=>"https://integrate.api.nvidia.com/v1/chat/completions".into(),
            Provider::Custom=>self.account_or_endpoint.trim().to_owned(),
            Provider::ChatGptPlan=>"https://api.openai.com/v1/responses".into()
        };
        let url=Url::parse(&url).map_err(|_|"Invalid HTTPS endpoint.")?;
        if url.scheme()!="https"||url.host_str().is_none()||!url.username().is_empty()||url.password().is_some()||url.query().is_some()||url.fragment().is_some()||(self.provider==Provider::Custom&&!url.path().ends_with("/chat/completions")){return Err("Use an HTTPS chat/completions URL without credentials or query parameters.".into());}
        // No local network/loopback/IP destinations for the cloud adapter.
        if self.provider==Provider::Custom{
            let host=url.host_str().unwrap_or("").to_ascii_lowercase();
            if host.parse::<std::net::IpAddr>().is_ok()||host=="localhost"||host.ends_with(".localhost")||!host.contains('.')||host.ends_with(".local")||host.ends_with(".internal"){return Err("Custom cloud endpoint must be a public HTTPS domain.".into());}
        }
        Ok(url)
    }
    pub fn key_slot(&self)->Result<String,String>{
        if self.provider==Provider::ChatGptPlan{return Err("ChatGPT plan requires browser sign-in, not an API key.".into());}
        let url=self.endpoint()?;
        let hash=Sha256::digest(url.as_str().as_bytes());
        Ok(format!("Soulbot/Cloud/{}/{:x}",self.provider.id(),hash))
    }
    pub fn free_model(&self)->bool{match self.provider{
        Provider::Gemini=>matches!(self.model.as_str(),"gemini-3.5-flash-lite"|"gemini-3.1-flash-lite"),
        Provider::Groq=>matches!(self.model.as_str(),"openai/gpt-oss-120b"|"openai/gpt-oss-20b"|"qwen/qwen3.8-27b"),
        Provider::Cloudflare=>matches!(self.model.as_str(),"@cf/google/gemma-4-26b-a4b-it"|"@cf/zai-org/glm-4.7-flash"|"@cf/meta/llama-3.1-8b-instruct-fp8-fast"|"@cf/meta/llama-3.2-3b-instruct"),
        Provider::OpenRouter=>self.model=="openrouter/free"||self.model.ends_with(":free"),
        Provider::Cohere=>self.model=="command-a-plus-05-2026",
        Provider::Nvidia|Provider::OpenAi|Provider::Anthropic|Provider::Custom|Provider::ChatGptPlan=>false,
    }}
    pub fn eligible(&self,free_only:bool)->bool{
        // The signed-in plan is separately authorized by the owner through
        // the native plan dialog. It uses plan allowance / optional credits
        // permitted in ChatGPT settings, not a metered API-key route.
        if !self.enabled||self.valid().is_err(){return false;}
        if self.provider==Provider::ChatGptPlan{return true;}
        if free_only{
            self.free_model()&&(self.provider==Provider::OpenRouter||self.free_account_confirmed)
        }else{(self.free_model()&&(self.provider==Provider::OpenRouter||self.free_account_confirmed))||self.allow_paid}
    }
    pub fn valid(&self)->Result<(),String>{
        if self.provider==Provider::ChatGptPlan&&(!self.account_or_endpoint.is_empty()||self.free_account_confirmed||self.allow_paid){return Err("ChatGPT plan uses only the signed-in connection.".into());}
        if self.model.is_empty()||self.model.len()>160||!self.model.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'|b':'|b'@')){return Err("Enter a valid model identifier.".into());}
        if self.priority>100{return Err("Priority must be between 0 and 100.".into());}
        self.endpoint().map(|_|())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct CloudSettings{pub cloud_automatic:bool,#[serde(default)] pub preferred_provider:Option<Provider>,pub free_only:bool,#[serde(default)] pub cloud_mode_approved:bool,#[serde(default)] pub paid_mode_approved:bool,#[serde(default,skip_serializing)] pub race_free:bool,#[serde(default)] pub priority_order_customized:bool,pub providers:Vec<ProviderConfig>}
impl Default for CloudSettings{fn default()->Self{Self{cloud_automatic:false,preferred_provider:None,free_only:true,cloud_mode_approved:false,paid_mode_approved:false,race_free:false,priority_order_customized:false,providers:Provider::all().into_iter().enumerate().map(|(i,p)|ProviderConfig::default_for(p,(i+1) as u8)).collect()}}}
impl CloudSettings{
    /// A valid existing nine-provider settings file keeps all values; the newly
    /// added sign-in provider starts disabled and never changes the active mode.
    pub fn migrate_legacy(&mut self){
        self.race_free=false;
        if self.providers.len()+1==Provider::all().len()&&self.providers.iter().all(|p|p.provider!=Provider::ChatGptPlan){
            self.providers.push(ProviderConfig::default_for(Provider::ChatGptPlan,10));
        }
    }
    pub fn validate(&self)->Result<(),String>{
        if self.providers.len()!=Provider::all().len(){return Err("Invalid provider list.".into());}
        let mut seen=std::collections::BTreeSet::new();
        for p in &self.providers{
            if !seen.insert(p.provider){return Err("Duplicate cloud provider.".into());}
            if p.account_or_endpoint.len()>512||p.model.len()>160||p.priority>100{return Err("Invalid provider settings.".into());}
            if p.enabled{p.valid()?;}
        }Ok(())
    }
    pub fn ordered(&self)->Vec<&ProviderConfig>{
        if !self.cloud_automatic{return vec![];}
        let mut configs=self.providers.iter().filter(|p|p.eligible(self.free_only)&&self.preferred_provider.is_none_or(|selected|p.provider==selected)).collect::<Vec<_>>();
        configs.sort_by_key(|p|(p.priority,p.provider));configs
    }
    fn provider_order(&self)->Vec<Provider>{
        let mut rows=self.providers.iter().collect::<Vec<_>>();
        rows.sort_by_key(|p|(p.priority,p.provider));
        rows.into_iter().map(|p|p.provider).collect()
    }
    fn assign_order(&mut self,order:&[Provider]){
        for (i,p) in order.iter().enumerate(){
            if let Some(config)=self.providers.iter_mut().find(|c|c.provider==*p){config.priority=(i+1) as u8;}
        }
    }
    /// Every card is movable, including disabled/unconfigured cards. Changes
    /// alter rank only; credentials, eligibility and approval remain untouched.
    pub fn move_provider(&mut self,provider:Provider,up:bool)->bool{
        let mut order=self.provider_order();
        let Some(index)=order.iter().position(|p|*p==provider)else{return false;};
        let destination=if up{index.checked_sub(1)}else if index+1<order.len(){Some(index+1)}else{None};
        let Some(destination)=destination else{return false;};
        order.swap(index,destination);self.assign_order(&order);self.priority_order_customized=true;true
    }
    /// Explicit activation of Automatic migrates a legacy fixed-plan choice.
    /// Keep the previously selected plan first by default, but never override
    /// the ranking if the owner already manually arranged it.
    pub fn activate_automatic(&mut self){
        if self.preferred_provider==Some(Provider::ChatGptPlan)&&!self.priority_order_customized{
            let mut order=self.provider_order();order.retain(|p|*p!=Provider::ChatGptPlan);order.insert(0,Provider::ChatGptPlan);self.assign_order(&order);
        }
        self.cloud_automatic=true;self.preferred_provider=None;
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Failure{Quota,QuotaUntil(u64),Auth,Unavailable,Timeout,Interrupted,Cancelled}
impl Failure{fn cooldown(self)->Duration{match self{Self::Quota=>Duration::from_secs(300),Self::QuotaUntil(seconds)=>Duration::from_secs(seconds.clamp(5,86400)),Self::Auth=>Duration::from_secs(1800),Self::Timeout=>Duration::from_secs(3),_=>Duration::from_secs(12)}}}
/// Events belong to an individual route; only the committed winner may
/// forward any text. Closing a worker aborts its HTTP future and body stream.
pub enum CloudEvent { Text(Provider,String), Progress(Provider), Model(Provider,String), Finished(Provider,Result<String,Failure>) }
pub struct CloudAttempt(Option<Box<dyn FnOnce()+Send>>);
impl CloudAttempt { pub fn new(cancel:impl FnOnce()+Send+'static)->Self{Self(Some(Box::new(cancel)))} }
impl Drop for CloudAttempt {fn drop(&mut self){if let Some(cancel)=self.0.take(){cancel();}}}
#[derive(Clone,Copy)]
pub struct RaceLimits{pub first_text:Duration,pub total_before_speech:Duration,pub idle_after_speech:Duration,pub max_after_speech:Duration}
impl Default for RaceLimits{fn default()->Self{Self{first_text:Duration::from_millis(2200),total_before_speech:Duration::from_secs(5),idle_after_speech:Duration::from_secs(4),max_after_speech:Duration::from_secs(18)}}}
struct ActiveAttempt{_control:CloudAttempt,deadline:Instant,pending:String,model:String}
fn without_call_control(text:&str)->&str{
    let text=text.trim_start();
    ["CONTINUE\n","END_CALL\n","CONTINUE\r\n","END_CALL\r\n"].into_iter().find_map(|prefix|text.strip_prefix(prefix)).unwrap_or(text).trim_start()
}
fn useful_spoken(text:&str)->bool{
    const TRANSCRIPT_PREFIX:&str="SOULBOT_TRANSCRIPT ";
    let raw=text.trim_start();
    // Stream chunks can split the call-control marker itself. Do not commit
    // before the marker is complete (or a real non-marker answer appears).
    if ["CONTINUE","END_CALL"].iter().any(|marker|marker.starts_with(raw.trim_end())){return false;}
    let mut spoken=without_call_control(text);
    // A structured transcript-only preamble is not an audible response.
    // Buffer it intact until a provider produces independent answer text.
    if TRANSCRIPT_PREFIX.starts_with(spoken.trim_end())||spoken.starts_with(TRANSCRIPT_PREFIX){
        let Some((_,answer))=spoken.split_once('\n')else{return false;};
        spoken=answer.trim_start();
    }
    let spoken=spoken.trim();
    !matches!(spoken,"CONTINUE"|"END_CALL")&&spoken.chars().any(|c|c.is_alphanumeric())
}
#[derive(Default)]
pub struct CloudRouter { blocked:Mutex<BTreeMap<Provider,(Instant,Failure)>>,plan_paused:Mutex<Option<Failure>> }
impl CloudRouter{
    pub fn clear(&self){if let Ok(mut blocked)=self.blocked.lock(){blocked.clear();}if let Ok(mut paused)=self.plan_paused.lock(){*paused=None;}}
    pub fn clear_provider(&self,provider:Provider){
        if let Ok(mut blocked)=self.blocked.lock(){blocked.remove(&provider);}
        if provider==Provider::ChatGptPlan{if let Ok(mut paused)=self.plan_paused.lock(){*paused=None;}}
    }
    pub fn state(&self,provider:Provider)->&'static str{
        if provider==Provider::ChatGptPlan{if let Some(f)=self.plan_paused.lock().ok().and_then(|p|*p){return match f{Failure::Auth=>"authorization rejected; reconnect",_=>"quota limited; manage usage and retry"};}}
        match self.blocked.lock().ok().and_then(|b|b.get(&provider).copied()).filter(|(until,_)|*until>Instant::now()).map(|(_,f)|f){
            Some(Failure::Quota|Failure::QuotaUntil(_))=>"quota limited",Some(Failure::Auth)=>"authorization or billing rejected",Some(Failure::Timeout)=>"response timed out",Some(_)=>"temporarily unavailable",None=>"available to try"
        }
    }
    fn block(&self,provider:Provider,failure:Failure){
        if provider==Provider::ChatGptPlan&&matches!(failure,Failure::Quota|Failure::QuotaUntil(_)|Failure::Auth){if let Ok(mut paused)=self.plan_paused.lock(){*paused=Some(failure);}return;}
        if !matches!(failure,Failure::Cancelled|Failure::Interrupted){if let Ok(mut b)=self.blocked.lock(){b.insert(provider,(Instant::now()+failure.cooldown(),failure));}}
    }
    fn blocked(&self,provider:Provider)->bool{if provider==Provider::ChatGptPlan&&self.plan_paused.lock().is_ok_and(|p|p.is_some()){return true;}self.blocked.lock().is_ok_and(|b|b.get(&provider).is_some_and(|(until,_)|*until>Instant::now()))}
    /// At most one provider is active per request, including legacy settings.
    /// Before speech, bounded fallback; after speech, finish the winner only.
    pub fn route_stream<F>(&self,settings:&CloudSettings,limits:RaceLimits,cancel:&AtomicBool,start:F,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(Provider,String)>,String>
    where F:FnMut(&ProviderConfig,mpsc::Sender<CloudEvent>)->Result<Option<CloudAttempt>,Failure>{
        self.route_stream_attributed(settings,limits,cancel,start,emit).map(|result|result.map(|(provider,_,text)|(provider,text)))
    }
    pub fn route_stream_attributed<F>(&self,settings:&CloudSettings,limits:RaceLimits,cancel:&AtomicBool,start:F,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(Provider,String,String)>,String>
    where F:FnMut(&ProviderConfig,mpsc::Sender<CloudEvent>)->Result<Option<CloudAttempt>,Failure>{
        self.route_stream_with_source(settings,limits,cancel,start,&mut |_,_|{},emit)
    }
    pub fn route_stream_with_source<F>(&self,settings:&CloudSettings,limits:RaceLimits,cancel:&AtomicBool,mut start:F,source:&mut dyn FnMut(Provider,&str),emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<Option<(Provider,String,String)>,String>
    where F:FnMut(&ProviderConfig,mpsc::Sender<CloudEvent>)->Result<Option<CloudAttempt>,Failure>{
        let width=1;
        let (tx,rx)=mpsc::channel();let mut candidates=settings.ordered().into_iter();
        let mut active=BTreeMap::<Provider,ActiveAttempt>::new();let started=Instant::now();let deadline=started+limits.total_before_speech;
        let mut winner=None::<Provider>;let mut winner_model=String::new();let mut output=String::new();let mut idle_deadline=deadline;let mut max_deadline=deadline;
        let mut exhausted=false;
        loop{
            if cancel.load(Ordering::Acquire){return Err("Cloud reply cancelled.".into());}
            let now=Instant::now();
            if let Some(selected)=winner{
                if now>=idle_deadline||now>=max_deadline{self.block(selected,Failure::Timeout);if selected==Provider::ChatGptPlan{return Err("ChatGPT plan response timed out before completion.".into());}return Ok(Some((selected,winner_model,output)));}
            }else{
                if now>=deadline{for provider in active.keys(){self.block(*provider,Failure::Timeout);}return Ok(None);}
                let expired=active.iter().filter(|(_,job)|now>=job.deadline).map(|(p,_)|*p).collect::<Vec<_>>();
                for provider in expired{active.remove(&provider);self.block(provider,Failure::Timeout);}
                while active.len()<width&&!exhausted{
                    let Some(config)=candidates.next()else{exhausted=true;break;};
                    if self.blocked(config.provider){continue;}
                    match start(config,tx.clone()){
                        Ok(Some(control))=>{active.insert(config.provider,ActiveAttempt{_control:control,deadline:(Instant::now()+limits.first_text).min(deadline),pending:String::new(),model:if config.model=="openrouter/free"{"automatic (model not reported)".into()}else{config.model.clone()}});},
                        Ok(None)=>{},Err(Failure::Cancelled)=>return Err("Cloud reply cancelled.".into()),Err(f)=>self.block(config.provider,f),
                    }
                }
                if active.is_empty()&&exhausted{return Ok(None);}
            }
            let next=if winner.is_some(){idle_deadline.min(max_deadline)}else{active.values().map(|job|job.deadline).min().unwrap_or(deadline).min(deadline)};
            let wait=next.saturating_duration_since(Instant::now()).min(Duration::from_millis(25));
            let event=match rx.recv_timeout(wait){Ok(event)=>event,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(mpsc::RecvTimeoutError::Disconnected)=>{if winner==Some(Provider::ChatGptPlan){return Err("ChatGPT plan response interrupted before completion.".into());}return Ok(winner.map(|p|(p,winner_model,output)))}};
            let provider=match &event{CloudEvent::Text(p,_)|CloudEvent::Progress(p)|CloudEvent::Model(p,_)|CloudEvent::Finished(p,_)=>*p};
            if !active.contains_key(&provider)||winner.is_some_and(|p|p!=provider){continue;}
            match event{
                CloudEvent::Progress(_)=>{
                    // Real answer tokens (not reasoning or control markers) show
                    // the route is responsive. Give it a modest moving deadline
                    // for a complete sentence; never exceed the global deadline.
                    if winner.is_none(){if let Some(job)=active.get_mut(&provider){job.deadline=job.deadline.max((Instant::now()+Duration::from_millis(1200)).min(deadline));}}
                },
                CloudEvent::Model(_,model)=>{
                    if let Some(job)=active.get_mut(&provider){job.model=model.clone();}
                    if winner==Some(provider){winner_model=model;source(provider,&winner_model);}
                },
                CloudEvent::Text(_,part)=>{
                    if winner.is_none(){
                        let job=active.get_mut(&provider).unwrap();job.pending.push_str(&part);
                        if !useful_spoken(&job.pending){continue;}
                        let first=std::mem::take(&mut job.pending);winner_model=job.model.clone();
                        active.retain(|p,_|*p==provider);winner=Some(provider);max_deadline=Instant::now()+limits.max_after_speech;
                        source(provider,&winner_model);emit(&first)?;output.push_str(&first);
                    }else{emit(&part)?;output.push_str(&part);}
                    idle_deadline=Instant::now()+limits.idle_after_speech;
                },
                CloudEvent::Finished(_,result)=>{
                    let model=active.remove(&provider).map(|job|job.model).unwrap_or_default();
                    match (winner,result){
                        (Some(p),Ok(_))=>return Ok(Some((p,winner_model,output))),
                        (Some(p),Err(f))=>{self.block(p,if f==Failure::Interrupted{Failure::Unavailable}else{f});if p==Provider::ChatGptPlan{return Err(match f{Failure::Quota|Failure::QuotaUntil(_)=>"ChatGPT plan usage limit reached. Manage usage in ChatGPT settings.",_=>"ChatGPT plan response interrupted before completion."}.into());}return Ok(Some((p,winner_model,output)));},
                        (None,Ok(text)) if useful_spoken(&text)=>{source(provider,&model);emit(&text)?;return Ok(Some((provider,model,text)));},
                        (None,Ok(_))=>self.block(provider,Failure::Unavailable),
                        (None,Err(f))=>self.block(provider,f),
                    }
                }
            }
        }
    }
    pub fn route<F>(&self,settings:&CloudSettings,cancel:&AtomicBool,mut attempt:F)->Result<Option<(Provider,String)>,String>
    where F:FnMut(&ProviderConfig)->Result<Option<String>,Failure>{
        for config in settings.ordered(){
            if cancel.load(Ordering::Acquire){return Err("Cloud reply cancelled.".into());}
            if self.blocked(config.provider){continue;}
            match attempt(config){
                Ok(Some(text))=>return Ok(Some((config.provider,text))),
                Ok(None)=>continue, // no key configured
                Err(Failure::Cancelled)=>return Err("Cloud reply cancelled.".into()),
                Err(Failure::Interrupted)=>return Err("Cloud stream interrupted after output; no duplicate fallback.".into()),
                Err(failure)=>self.block(config.provider,failure)
            }
        }
        Ok(None)
    }
}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct KeyQuota{pub is_free_tier:Option<bool>,pub limit_remaining:Option<f64>}
/// Read-only, authenticated provider-specific endpoint. No model request or
/// account changes. Never send this credential to another destination.
pub fn openrouter_key_quota(key:&str)->Result<KeyQuota,String>{
    let client=Client::builder().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(8)).redirect(Policy::none()).build().map_err(|_|"Could not initialize quota check.")?;
    let response=client.get("https://openrouter.ai/api/v1/key").bearer_auth(key).send().map_err(|_|"Provider quota check unavailable.")?;
    if !response.status().is_success(){return Err("Provider did not authorize a quota check.".into());}
    let mut body=String::new();
    response.take(16384).read_to_string(&mut body).map_err(|_|"Quota response unavailable.")?;
    let value:Value=serde_json::from_str(&body).map_err(|_|"Invalid quota response.")?;
    let data=&value["data"];
    if !data.is_object(){return Err("Quota information unavailable.".into());}
    Ok(KeyQuota{is_free_tier:data["is_free_tier"].as_bool(),limit_remaining:data["limit_remaining"].as_f64().filter(|n|n.is_finite()&&*n>=0.0)})
}
fn http_failure(status:u16)->Failure{match status{402|429=>Failure::Quota,401|403=>Failure::Auth,_=>Failure::Unavailable}}
struct CloudHttp{runtime:tokio::runtime::Runtime,client:reqwest::Client}
static HTTP:OnceLock<Result<CloudHttp,Failure>>=OnceLock::new();
fn cloud_http()->Result<&'static CloudHttp,Failure>{
    HTTP.get_or_init(||{
        let runtime=tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_name("soulbot-cloud").build().map_err(|_|Failure::Unavailable)?;
        let client=reqwest::Client::builder().connect_timeout(Duration::from_secs(2)).timeout(Duration::from_secs(20)).pool_idle_timeout(Duration::from_secs(120)).redirect(Policy::none()).build().map_err(|_|Failure::Unavailable)?;
        Ok(CloudHttp{runtime,client})
    }).as_ref().map_err(|failure|*failure)
}
/// One cancellable HTTP stream, shared keep-alive client/runtime. Credentials
/// are used only for the endpoint configured for this exact provider.
fn binary_context_request(messages:&[ChatMessage])->bool{
    messages.first().is_some_and(|m|m.role=="system"&&m.content.starts_with("You are a silent conversational turn-taking classifier"))
}
fn completion_body(config:&ProviderConfig,messages:&[ChatMessage],max_tokens:usize)->Value{
    let mut scoped=messages.to_vec();
    if let Some(first)=scoped.first_mut().filter(|m|m.role=="system"&&!binary_context_request(messages)){
        first.content.push_str(&format!("\nCurrent reply is generated using {} model {} for text only. Mention this only when asked. After any required control or transcript-correction preamble, start with a brief complete spoken sentence containing the useful point; expand naturally when the request warrants detail.",config.provider.name(),config.model));
    }
    if config.provider==Provider::ChatGptPlan{
        let input=scoped.iter().map(|m|json!({"role":if m.role=="system"{"developer"}else{m.role},"content":m.content})).collect::<Vec<_>>();
        return json!({"model":config.model,"input":input,"store":false,"stream":true});
    }
    let rows=scoped.iter().map(|m|json!({"role":m.role,"content":m.content})).collect::<Vec<_>>();
    let mut body=json!({"model":config.model,"messages":rows,"stream":true,"max_tokens":max_tokens.min(1024)});
    if config.provider==Provider::OpenAi{body.as_object_mut().unwrap().remove("max_tokens");body["max_completion_tokens"]=json!(max_tokens.min(1024));}
    if config.provider==Provider::Anthropic{
        let system=scoped.iter().filter(|m|m.role=="system").map(|m|m.content.as_str()).collect::<Vec<_>>().join("\n\n");
        body["system"]=json!(system);
        body["messages"]=json!(scoped.iter().filter(|m|matches!(m.role,"user"|"assistant")).map(|m|json!({"role":m.role,"content":m.content})).collect::<Vec<_>>());
    }
    // Gemini fast text modes should not use high thinking by default.
    if config.provider==Provider::Gemini&&(config.model.starts_with("gemini-3")||config.model.starts_with("gemini-4"))&&!config.model.contains("lite"){
        body["reasoning_effort"]=json!("low");
    }
    // Gemma 4 explicitly supports disabling internal reasoning in its chat
    // template. Normal spoken conversation does not need hidden thinking.
    if config.provider==Provider::Cloudflare&&config.model=="@cf/google/gemma-4-26b-a4b-it"{
        body["chat_template_kwargs"]=json!({"enable_thinking":false});
    }
    body
}
pub fn start_stream_completion(config:&ProviderConfig,key:&str,messages:&[ChatMessage],max_tokens:usize,events:mpsc::Sender<CloudEvent>)->Result<CloudAttempt,Failure>{
    let http=cloud_http()?;let client=&http.client;let url=config.endpoint().map_err(|_|Failure::Unavailable)?;
    let request=client.post(url);
    let request=if config.provider==Provider::Anthropic{request.header("x-api-key",key).header("anthropic-version","2026-10-21")}else{request.bearer_auth(key)};
    let request=request.json(&completion_body(config,messages,max_tokens));let provider=config.provider;let spoken=crate::voice_reply::spoken_request(messages);
    Ok(launch_stream_for(http,request,provider,spoken,binary_context_request(messages),events))
}
#[cfg(test)]
fn launch_stream(http:&CloudHttp,request:reqwest::RequestBuilder,provider:Provider,spoken:bool,events:mpsc::Sender<CloudEvent>)->CloudAttempt{
    launch_stream_for(http,request,provider,spoken,false,events)
}
fn launch_stream_for(http:&CloudHttp,request:reqwest::RequestBuilder,provider:Provider,spoken:bool,binary:bool,events:mpsc::Sender<CloudEvent>)->CloudAttempt{
    let task=http.runtime.spawn(async move{
        let result=async {
            let mut response=request.send().await.map_err(|_|Failure::Unavailable)?;
            if !response.status().is_success(){
                if response.status().as_u16()==429{
                    if let Some(seconds)=response.headers().get("retry-after").and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok()){return Err(Failure::QuotaUntil(seconds));}
                }
                return Err(http_failure(response.status().as_u16()));
            }
            let mut decoder=SseDecoder::new(provider,spoken);let mut pending=Vec::new();let mut total=0usize;let mut reported_model=false;
            let mut emit=|part:&str|if binary{Ok(())}else{events.send(CloudEvent::Text(provider,part.to_owned())).map_err(|_|"Cloud attempt no longer active".to_owned())};
            while !decoder.done {
                let Some(chunk)=response.chunk().await.map_err(|_|decoder.failure())?else{break;};
                total=total.saturating_add(chunk.len());if total>4*1024*1024{return Err(decoder.failure());}
                pending.extend_from_slice(&chunk);
                while let Some(end)=pending.iter().position(|b|*b==b'\n'){
                    if end>262144{return Err(decoder.failure());}
                    let line=std::str::from_utf8(&pending[..end]).map_err(|_|decoder.failure())?;
                    if !reported_model{if let Some(model)=reported_sse_model(line){let _=events.send(CloudEvent::Model(provider,model));reported_model=true;}}
                    if decoder.line(line,&mut emit)?{let _=events.send(CloudEvent::Progress(provider));}pending.drain(..=end);if decoder.done{break;}
                }
                if pending.len()>262144&&!decoder.done{return Err(decoder.failure());}
            }
            if !decoder.done&&!pending.is_empty(){let line=std::str::from_utf8(&pending).map_err(|_|decoder.failure())?;if !reported_model{if let Some(model)=reported_sse_model(line){let _=events.send(CloudEvent::Model(provider,model));}}if decoder.line(line,&mut emit)?{let _=events.send(CloudEvent::Progress(provider));}}
            let truncated=decoder.truncated;
            let result=decoder.finish(&mut emit)?;
            if binary{
                // A disconnected or unfinished SSE stream must never authorize
                // speech on the basis of an initial digit alone.
                if truncated||!matches!(result.trim(),"0"|"1"){return Err(Failure::Unavailable);}
                events.send(CloudEvent::Text(provider,result.trim().into())).map_err(|_|Failure::Cancelled)?;
            }
            Ok(result)
        }.await;
        let _=events.send(CloudEvent::Finished(provider,result));
    });
    let abort=task.abort_handle();CloudAttempt::new(move||abort.abort())
}
fn reported_sse_model(line:&str)->Option<String>{
    let data=line.trim().strip_prefix("data:")?.trim();let value:Value=serde_json::from_str(data).ok()?;
    let raw=value["model"].as_str().or_else(||value["message"]["model"].as_str()).or_else(||value["response"]["model"].as_str())?;
    if raw.is_empty()||raw.len()>160||raw.chars().any(|c|c.is_control())||raw=="openrouter/free"{return None;}
    Some(raw.to_owned())
}
struct SseDecoder{provider:Provider,spoken:bool,result:String,done:bool,truncated:bool,tail:crate::voice_reply::SpokenTail,raw_prefix:String}
impl SseDecoder{
    fn new(provider:Provider,spoken:bool)->Self{Self{provider,spoken,result:String::new(),done:false,truncated:false,tail:Default::default(),raw_prefix:String::new()}}
    fn failure(&self)->Failure{if self.result.is_empty(){Failure::Unavailable}else{Failure::Interrupted}}
    fn push(&mut self,part:String,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<(),Failure>{
        if !part.is_empty(){emit(&part).map_err(|_|Failure::Interrupted)?;self.result.push_str(&part);}Ok(())
    }
    fn line(&mut self,line:&str,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<bool,Failure>{
        if self.done{return Ok(false);}
        let Some(data)=line.trim().strip_prefix("data:").map(str::trim)else{return Ok(false);};
        if data=="[DONE]"{if self.provider==Provider::ChatGptPlan{return Err(self.failure());}self.done=true;return Ok(false);}
        let Ok(value)=serde_json::from_str::<Value>(data)else{return Ok(false);};
        if value.get("error").is_some_and(|e|!e.is_null())||value["type"].as_str()==Some("error"){
            let code=value["code"].as_str().or_else(||value["error"]["code"].as_str()).unwrap_or_default();
            return Err(if self.provider==Provider::ChatGptPlan&&code=="subscription_sharing_usage_limit_exceeded"{Failure::Quota}else if self.provider==Provider::ChatGptPlan&&code=="subscription_sharing_usage_unavailable"{Failure::Unavailable}else{self.failure()});
        }
        let choice=&value["choices"][0];let event=value["type"].as_str().unwrap_or("");
        if self.provider==Provider::ChatGptPlan&&matches!(event,"response.failed"|"response.incomplete"){
            let code=value["response"]["error"]["code"].as_str().unwrap_or("");
            return Err(if code=="subscription_sharing_usage_limit_exceeded"{Failure::Quota}else if code=="subscription_sharing_usage_unavailable"{Failure::Unavailable}else{self.failure()});
        }
        let (delta,finish)=match self.provider{
            Provider::ChatGptPlan=>(if event=="response.output_text.delta"{value["delta"].as_str().unwrap_or("")}else{""},if event=="response.completed"{Some("complete")}else{None}),
            Provider::Cohere=>(if event=="content-delta"{value["delta"]["message"]["content"]["text"].as_str().unwrap_or("")}else{""},if event=="message-end"{Some(value["delta"]["finish_reason"].as_str().unwrap_or("COMPLETE"))}else{None}),
            Provider::Anthropic=>(if event=="content_block_delta"{value["delta"]["text"].as_str().unwrap_or("")}else{""},if event=="message_delta"{value["delta"]["stop_reason"].as_str()}else if event=="message_stop"{Some("end_turn")}else{None}),
            _=>(choice["delta"]["content"].as_str().unwrap_or(""),choice["finish_reason"].as_str())
        };
        // The transcript correction may be much longer than a control line.
        // Keep a bounded prefix sufficient to inspect both the header and the
        // first actual answer. Header tokens indicate responsive generation,
        // but only useful_spoken() can commit a provider to playback.
        const PROGRESS_PREFIX_LIMIT:usize=32768;
        if self.raw_prefix.len()<PROGRESS_PREFIX_LIMIT&&!useful_spoken(&self.raw_prefix){
            self.raw_prefix.push_str(&delta.chars().take(PROGRESS_PREFIX_LIMIT-self.raw_prefix.chars().count().min(PROGRESS_PREFIX_LIMIT)).collect::<String>());
        }
        let prefix=self.raw_prefix.trim();
        let reserved_prefix=["CONTINUE","END_CALL"].iter().any(|marker|marker.starts_with(prefix));
        let correction_progress=without_call_control(&self.raw_prefix).starts_with("SOULBOT_TRANSCRIPT ");
        let progress=!reserved_prefix&&(useful_spoken(&self.raw_prefix)||correction_progress)&&delta.chars().any(|c|c.is_alphanumeric());
        if !delta.is_empty(){let part=if self.spoken{self.tail.push(delta)}else{delta.to_owned()};self.push(part,emit)?;}
        if let Some(reason)=finish{
            self.truncated=matches!(reason,"length"|"MAX_TOKENS"|"max_tokens");
            let part=if self.spoken{std::mem::take(&mut self.tail).finish(matches!(reason,"length"|"MAX_TOKENS"|"max_tokens"))}else{String::new()};self.push(part,emit)?;self.done=true;
        }Ok(progress)
    }
    fn finish(mut self,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,Failure>{
        if !self.done{return Err(self.failure());}
        if self.spoken{let part=std::mem::take(&mut self.tail).finish(false);self.push(part,emit)?;}
        if self.result.trim().is_empty(){return Err(Failure::Unavailable);}Ok(self.result)
    }
}
#[cfg(test)]
fn decode_sse(mut reader:impl std::io::BufRead,provider:Provider,spoken:bool,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,Failure>{
    let mut decoder=SseDecoder::new(provider,spoken);let mut line=String::new();
    while !decoder.done{
        if cancel.load(Ordering::Acquire){return Err(Failure::Cancelled);}
        line.clear();let n=reader.read_line(&mut line).map_err(|_|decoder.failure())?;if n==0{break;}if n>262144{return Err(decoder.failure());}
        decoder.line(&line,emit)?;
    }decoder.finish(emit)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn race_settings()->CloudSettings{let mut settings=CloudSettings::default();settings.cloud_automatic=true;for p in settings.providers.iter_mut().filter(|p|matches!(p.provider,Provider::Gemini|Provider::Groq|Provider::Cloudflare)){p.enabled=true;p.free_account_confirmed=true;if p.provider==Provider::Cloudflare{p.account_or_endpoint="0123456789abcdef0123456789abcdef".into();}}settings}
    fn race_limits()->RaceLimits{RaceLimits{first_text:Duration::from_millis(120),total_before_speech:Duration::from_millis(350),idle_after_speech:Duration::from_millis(100),max_after_speech:Duration::from_millis(400)}}
    #[test]fn actual_http_sse_sequential_fallback_uses_only_one_live_stream(){
        use std::{io::{Read,Write},net::TcpListener,thread};
        fn endpoint(delay:u64,word:&'static str)->(String,thread::JoinHandle<()>) {
            let listener=TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();
            let job=thread::spawn(move||{let (mut conn,_)=listener.accept().unwrap();conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();let mut b=[0;1024];let _=conn.read(&mut b);thread::sleep(Duration::from_millis(delay));
                let body=if word=="Slow reply."{"data: {\"error\":{}}\n\n".to_owned()}else{format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{word}\"}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\n")};
                let head=format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());let _=conn.write_all(head.as_bytes());for part in body.as_bytes().chunks(7){if conn.write_all(part).is_err(){break;}}});
            (format!("http://{address}/synthetic-only"),job)
        }
        let (slow,slow_job)=endpoint(130,"Slow reply.");let(fast,fast_job)=endpoint(15,"Fast reply.");let http=cloud_http().unwrap();let settings=race_settings();let router=CloudRouter::default();let mut output=String::new();
        let reply=router.route_stream(&settings,RaceLimits{first_text:Duration::from_secs(2),..race_limits()},&AtomicBool::new(false),|p,tx|{
            let url=if p.provider==Provider::Gemini{&slow}else{&fast};Ok(Some(launch_stream(http,http.client.get(url),p.provider,true,tx)))
        },&mut |part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(reply,(Provider::Groq,"Fast reply.".into()));assert_eq!(output,"Fast reply.");slow_job.join().unwrap();fast_job.join().unwrap();
    }
    #[test]fn binary_context_request_preserves_history_and_never_uses_spoken_policy(){
        use std::{io::{Read,Write},net::TcpListener,thread};
        let messages=vec![ChatMessage{role:"system",content:"You are a silent conversational turn-taking classifier. Output exactly 0 or 1.".into()},ChatMessage{role:"user",content:"Earlier excerpt: Fenice uses Vulkan. CURRENT participant 2 said: Continue.".into()}];
        let plan=crate::voice_reply::voice_reply_plan(&messages,"Continue");
        let p=ProviderConfig::default_for(Provider::Groq,1);
        let body=completion_body(&p,&plan.messages,plan.max_tokens);
        assert_eq!(body["model"],p.model);assert_eq!(body["max_tokens"],6);
        assert_eq!(body["messages"][0]["content"],messages[0].content);
        assert!(body["messages"][1]["content"].as_str().unwrap().contains("Fenice uses Vulkan"));
        for (digit,finish,expected) in [("0",true,Some("0")),("1",true,Some("1")),("1.0",true,None),("1",false,None)]{
            let listener=TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();let expected_body=body.clone();
            let server=thread::spawn(move||{
                let (mut conn,_)=listener.accept().unwrap();conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut raw=Vec::new();let mut buf=[0u8;4096];
                loop{let n=conn.read(&mut buf).unwrap();assert!(n>0);raw.extend_from_slice(&buf[..n]);if let Some(split)=raw.windows(4).position(|w|w==b"\r\n\r\n"){
                    let header=String::from_utf8_lossy(&raw[..split]);let len=header.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v|v.parse::<usize>().ok())).unwrap();
                    if raw.len()>=split+4+len{let received:Value=serde_json::from_slice(&raw[split+4..split+4+len]).unwrap();assert_eq!(received,expected_body);break;}
                }}
                let mut data=format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{digit}\"}}}}]}}\n\n");
                if finish{data.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");}
                let header=format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len());
                conn.write_all(header.as_bytes()).unwrap();conn.write_all(data.as_bytes()).unwrap();
            });
            let http=cloud_http().unwrap();let (tx,rx)=mpsc::channel();let _attempt=launch_stream_for(http,http.client.post(format!("http://{address}/synthetic")).json(&body),Provider::Groq,false,true,tx);
            let mut heard=String::new();loop{match rx.recv_timeout(Duration::from_secs(4)).unwrap(){CloudEvent::Text(_,part)=>heard.push_str(&part),CloudEvent::Finished(_,result)=>{assert_eq!(result.ok().as_deref(),expected);break;},_=>{}}}
            assert_eq!(heard,expected.unwrap_or(""));server.join().unwrap();
        }
    }
    #[test]fn attribution_belongs_to_winner_and_uses_reported_model(){
        let settings=race_settings();let router=CloudRouter::default();let mut output=String::new();
        let reply=router.route_stream_attributed(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            let provider=p.provider;
            if provider==Provider::Gemini{let _=tx.send(CloudEvent::Model(provider,"losing-model".into()));}
            else {let _=tx.send(CloudEvent::Model(provider,"openai/gpt-oss-120b-actual".into()));let _=tx.send(CloudEvent::Text(provider,"Winner.".into()));let _=tx.send(CloudEvent::Finished(provider,Ok("Winner.".into())));}
            Ok(Some(CloudAttempt::new(||{})))
        },&mut|part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(reply,(Provider::Groq,"openai/gpt-oss-120b-actual".into(),"Winner.".into()));assert_eq!(output,"Winner.");
        assert_eq!(reported_sse_model(r#"data: {"model":"qwen/qwen3:free","choices":[]}"#).as_deref(),Some("qwen/qwen3:free"));
        assert_eq!(reported_sse_model(r#"data: {"model":"openrouter/free"}"#),None);
    }
    #[test]fn visible_token_progress_is_not_mistaken_for_a_stalled_provider(){
        use std::thread;
        let mut settings=race_settings();settings.race_free=false;
        let router=CloudRouter::default();let mut calls=vec![];let mut output=String::new();
        let reply=router.route_stream_attributed(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            let provider=p.provider;calls.push(provider);
            thread::spawn(move||{thread::sleep(Duration::from_millis(70));let _=tx.send(CloudEvent::Progress(provider));thread::sleep(Duration::from_millis(90));let _=tx.send(CloudEvent::Text(provider,"Complete sentence.".into()));let _=tx.send(CloudEvent::Finished(provider,Ok("Complete sentence.".into())));});
            Ok(Some(CloudAttempt::new(||{})))
        },&mut|part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(calls,vec![Provider::Gemini]);assert_eq!(reply.0,Provider::Gemini);assert_eq!(output,"Complete sentence.");
    }
    #[test]fn raw_progress_does_not_count_reasoning_or_a_partial_control_marker(){
        let mut decoder=SseDecoder::new(Provider::Gemini,true);let mut output=String::new();let mut emit=|part:&str|{output.push_str(part);Ok(())};
        assert!(!decoder.line(r#"data: {"choices":[{"delta":{"reasoning_content":"thinking"}}]}"#,&mut emit).unwrap());
        assert!(!decoder.line(r#"data: {"choices":[{"delta":{"content":"CONT"}}]}"#,&mut emit).unwrap());
        assert!(!decoder.line(r#"data: {"choices":[{"delta":{"content":"INUE\n"}}]}"#,&mut emit).unwrap());
        assert!(decoder.line(r#"data: {"choices":[{"delta":{"content":"Ciao, come"}}]}"#,&mut emit).unwrap());
        assert!(output.is_empty());
    }
    #[test]fn transcript_header_never_commits_provider_without_answer(){
        assert!(!useful_spoken("CONT"));assert!(!useful_spoken("END_CA"));
        assert!(!useful_spoken("CONTINUE\nSOULBOT_TRANS"));
        assert!(!useful_spoken("CONTINUE\r\nSOULBOT_TRANSCRIPT \"Ciao.\"\n"));
        assert!(!useful_spoken("SOULBOT_TRANSCRIPT null\n"));
        assert!(useful_spoken("END_CALL\nSOULBOT_TRANSCRIPT \"Ciao.\"\nA presto."));
        assert!(useful_spoken("CONTINUE\nSOULBOT_TRANSCRIPT null\nRisposta."));
        let mut settings=race_settings();let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();plan.priority=0;
        let router=CloudRouter::default();let mut attempted=Vec::new();let mut output=String::new();
        let winner=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            attempted.push(p.provider);
            if p.provider==Provider::ChatGptPlan{
                tx.send(CloudEvent::Text(p.provider,"CONTINUE\nSOULBOT_TRANSCRIPT \"Bad header only.\"\n".into())).unwrap();
                tx.send(CloudEvent::Finished(p.provider,Err(Failure::Unavailable))).unwrap();
            }else{
                tx.send(CloudEvent::Text(p.provider,"CONTINUE\nSOULBOT_TRANSCRIPT ".into())).unwrap();
                tx.send(CloudEvent::Text(p.provider,"null\nAnswer.".into())).unwrap();
                tx.send(CloudEvent::Finished(p.provider,Ok("CONTINUE\nSOULBOT_TRANSCRIPT null\nAnswer.".into()))).unwrap();
            }
            Ok(Some(CloudAttempt::new(||{})))
        },&mut |text|{output.push_str(text);Ok(())}).unwrap().unwrap();
        assert_eq!(attempted,[Provider::ChatGptPlan,Provider::Gemini]);assert_eq!(winner.0,Provider::Gemini);assert_eq!(output,"CONTINUE\nSOULBOT_TRANSCRIPT null\nAnswer.");
    }
    #[test]fn previously_parallel_setting_never_launches_second_provider_after_first_success(){
        use std::{sync::Arc,thread};
        let mut settings=race_settings();settings.race_free=true;let router=CloudRouter::default();let cancelled=Arc::new(Mutex::new(Vec::new()));let mut started=vec![];let mut output=String::new();
        let reply=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            let provider=p.provider;started.push(provider);let ended=cancelled.clone();let abort=Arc::new(AtomicBool::new(false));let flag=abort.clone();
            thread::spawn(move||{let (delay,text)=if provider==Provider::Gemini{(70,"Losing answer.")}else{(8,"Winning answer.")};thread::sleep(Duration::from_millis(delay));if flag.load(Ordering::Acquire){return;}
                let _=tx.send(CloudEvent::Text(provider,text.into()));let _=tx.send(CloudEvent::Finished(provider,Ok(text.into())));});
            Ok(Some(CloudAttempt::new(move||{abort.store(true,Ordering::Release);ended.lock().unwrap().push(provider);})))
        },&mut |part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(started,vec![Provider::Gemini]);assert_eq!(reply,(Provider::Gemini,"Losing answer.".into()));assert_eq!(output,"Losing answer.");assert!(cancelled.lock().unwrap().contains(&Provider::Gemini));
    }
    #[test]fn two_stalled_routes_time_out_then_third_wins(){
        let settings=race_settings();let router=CloudRouter::default();let mut started=Vec::new();let mut emitted=String::new();let start_time=Instant::now();
        let response=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            let provider=p.provider;started.push(provider);if provider==Provider::Cloudflare{let _=tx.send(CloudEvent::Text(provider,"Fallback works.".into()));let _=tx.send(CloudEvent::Finished(provider,Ok("Fallback works.".into())));}else{let _=tx.send(CloudEvent::Text(provider,"CONTINUE".into()));}Ok(Some(CloudAttempt::new(||{})))
        },&mut |part|{emitted.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(started,vec![Provider::Gemini,Provider::Groq,Provider::Cloudflare]);assert_eq!(response.0,Provider::Cloudflare);assert_eq!(emitted,"Fallback works.");assert!(start_time.elapsed()<Duration::from_secs(2));assert_eq!(router.state(Provider::Gemini),"response timed out");
    }
    #[test]fn winner_partial_timeout_keeps_completed_text_and_never_switches(){
        let settings=race_settings();let router=CloudRouter::default();let mut started=vec![];let mut output=String::new();
        let reply=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{started.push(p.provider);if p.provider==Provider::Gemini{let _=tx.send(CloudEvent::Text(p.provider,"First sentence.".into()));}Ok(Some(CloudAttempt::new(||{})))},&mut |part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(reply,(Provider::Gemini,"First sentence.".into()));assert_eq!(output,"First sentence.");assert_eq!(started.len(),1);assert_eq!(router.state(Provider::Gemini),"response timed out");
    }
    #[test]fn fallback_runs_one_at_a_time(){
        let mut settings=race_settings();settings.race_free=false;
        let router=CloudRouter::default();let mut calls=vec![];let mut output=String::new();
        let reply=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            calls.push(p.provider);if p.provider==Provider::Gemini{let _=tx.send(CloudEvent::Finished(p.provider,Err(Failure::Unavailable)));}else{let _=tx.send(CloudEvent::Text(p.provider,"Fallback.".into()));let _=tx.send(CloudEvent::Finished(p.provider,Ok("Fallback.".into())));}Ok(Some(CloudAttempt::new(||{})))
        },&mut|part|{output.push_str(part);Ok(())}).unwrap().unwrap();
        assert_eq!(calls,vec![Provider::Gemini,Provider::Groq]);assert_eq!(reply.0,Provider::Groq);assert_eq!(output,"Fallback.");
    }
    #[test]fn fixed_provider_and_paid_mode_never_race_and_fallback_is_bounded(){
        let mut settings=race_settings();settings.preferred_provider=Some(Provider::Gemini);let router=CloudRouter::default();let mut calls=vec![];
        let result=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,_|{calls.push(p.provider);Ok(Some(CloudAttempt::new(||{})))},&mut |_|panic!("no audio")).unwrap();assert!(result.is_none());assert_eq!(calls,vec![Provider::Gemini]);
        settings.preferred_provider=None;settings.free_only=false;let router=CloudRouter::default();let mut calls=vec![];
        let result=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{calls.push(p.provider);let _=tx.send(CloudEvent::Text(p.provider,"Answer.".into()));let _=tx.send(CloudEvent::Finished(p.provider,Ok("Answer.".into())));Ok(Some(CloudAttempt::new(||{})))},&mut |_|Ok(())).unwrap();assert!(result.is_some());assert_eq!(calls.len(),1);
    }
    #[test]fn cancellation_before_response_cancels_single_attempt(){
        use std::{sync::Arc,thread};let settings=race_settings();let cancel=Arc::new(AtomicBool::new(false));let c=cancel.clone();let ended=Arc::new(std::sync::atomic::AtomicUsize::new(0));let done=ended.clone();let router=CloudRouter::default();
        let stopper=thread::spawn(move||{thread::sleep(Duration::from_millis(35));c.store(true,Ordering::Release);});let result=router.route_stream(&settings,race_limits(),&cancel,|_,_|{let ended=done.clone();Ok(Some(CloudAttempt::new(move||{ended.fetch_add(1,Ordering::AcqRel);})) )},&mut |_|panic!("no audio"));stopper.join().unwrap();assert!(result.is_err());assert_eq!(ended.load(Ordering::Acquire),1);
    }
    #[test]fn local_default_zero_cloud_and_free_only_excludes_unverified_paid(){
        let mut s=CloudSettings::default();assert!(s.ordered().is_empty());
        s.cloud_automatic=true;
        for p in &mut s.providers{p.enabled=true;p.allow_paid=true;} // does not change Free only.
        assert_eq!(s.ordered().iter().map(|p|p.provider).collect::<Vec<_>>(),vec![Provider::OpenRouter]);
        s.providers[1].free_account_confirmed=true;assert_eq!(s.ordered()[0].provider,Provider::Groq);
    }
    #[test]fn selected_provider_never_routes_to_another_cloud_provider(){
        let mut s=CloudSettings::default();s.cloud_automatic=true;s.preferred_provider=Some(Provider::Gemini);
        for p in &mut s.providers{p.enabled=true;p.free_account_confirmed=true;}
        assert_eq!(s.ordered().iter().map(|p|p.provider).collect::<Vec<_>>(),vec![Provider::Gemini]);
        s.cloud_automatic=false;assert!(s.ordered().is_empty());
    }
    #[test]fn route_falls_back_in_priority_and_does_not_retry_partial_output(){
        let mut s=CloudSettings::default();s.cloud_automatic=true;
        for p in s.providers.iter_mut().filter(|p|matches!(p.provider,Provider::Gemini|Provider::Groq|Provider::OpenRouter)){p.enabled=true;p.free_account_confirmed=true;}
        let router=CloudRouter::default();let cancel=AtomicBool::new(false);let mut calls=vec![];
        let answer=router.route(&s,&cancel,|p|{calls.push(p.provider);if p.provider==Provider::Gemini{Err(Failure::Quota)}else{Ok(Some("Bonjour".into()))}}).unwrap().unwrap();
        assert_eq!(answer.0,Provider::Groq);assert_eq!(calls,vec![Provider::Gemini,Provider::Groq]);
        assert!(router.route(&s,&cancel,|_|Err(Failure::Interrupted)).is_err());
    }
    #[test]fn stream_success_then_truncation_and_partial_failure_are_distinct(){
        let cancel=AtomicBool::new(false);let mut output=String::new();
        let data=concat!("data: {\"choices\":[{\"delta\":{\"content\":\"Ciao! Un\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}\n\n");
        let text=decode_sse(data.as_bytes(),Provider::Groq,true,&cancel,&mut |part|{output.push_str(part);Ok(())}).unwrap();
        assert_eq!(text.trim(),"Ciao!");assert_eq!(output,text);
        let broken="data: {\"choices\":[{\"delta\":{\"content\":\"Ciao! \"}}]}\n";
        assert_eq!(decode_sse(broken.as_bytes(),Provider::Groq,false,&cancel,&mut |_|Ok(())),Err(Failure::Interrupted));
        assert_eq!(decode_sse("data: {\"error\":{}}\n".as_bytes(),Provider::Groq,true,&cancel,&mut |_|Ok(())),Err(Failure::Unavailable));
    }
    #[test]fn native_cohere_and_anthropic_text_events_ignore_non_text_controls(){
        let cancel=AtomicBool::new(false);
        let cohere="data: {\"type\":\"content-delta\",\"delta\":{\"message\":{\"content\":{\"text\":\"Ciao!\"}}}}\n\ndata: {\"type\":\"message-end\",\"delta\":{\"finish_reason\":\"COMPLETE\"}}\n";
        let anthropic="data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello!\"}}\n\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n";
        assert_eq!(decode_sse(cohere.as_bytes(),Provider::Cohere,true,&cancel,&mut |_|Ok(())).unwrap(),"Ciao!");
        assert_eq!(decode_sse(anthropic.as_bytes(),Provider::Anthropic,true,&cancel,&mut |_|Ok(())).unwrap(),"Hello!");
    }
    #[test]fn chatgpt_plan_is_an_explicitly_enabled_automatic_route_without_enabling_paid_api(){
        let mut settings=CloudSettings::default();settings.providers.pop();settings.race_free=true;
        let old=settings.providers.clone();settings.migrate_legacy();settings.validate().unwrap();assert_eq!(settings.providers.len(),10);assert!(!settings.race_free);assert_eq!(serde_json::to_value(Provider::ChatGptPlan).unwrap(),"chatGptPlan");
        assert_eq!(settings.providers[0].model,old[0].model);
        settings.cloud_automatic=true;
        let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();assert!(plan.key_slot().is_err());
        let paid=settings.providers.iter_mut().find(|p|p.provider==Provider::OpenAi).unwrap();paid.enabled=true;paid.allow_paid=true;
        for p in settings.providers.iter_mut().filter(|p|matches!(p.provider,Provider::Gemini|Provider::Groq)){p.enabled=true;p.free_account_confirmed=true;}
        assert_eq!(settings.ordered().iter().map(|p|p.provider).collect::<Vec<_>>(),[Provider::Gemini,Provider::Groq,Provider::ChatGptPlan]);
        settings.preferred_provider=Some(Provider::ChatGptPlan);assert_eq!(settings.ordered().iter().map(|p|p.provider).collect::<Vec<_>>(),[Provider::ChatGptPlan]);
        // Explicit Automatic activation preserves legacy active-plan preference
        // while broadening only on the owner's separate native approval.
        settings.activate_automatic();
        assert_eq!(settings.ordered().iter().map(|p|p.provider).collect::<Vec<_>>(),[Provider::ChatGptPlan,Provider::Gemini,Provider::Groq]);
        let router=CloudRouter::default();let mut attempted=Vec::new();let mut spoken=String::new();
        let reply=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            attempted.push(p.provider);
            if p.provider==Provider::ChatGptPlan{tx.send(CloudEvent::Finished(p.provider,Err(Failure::Quota))).unwrap();}
            else if p.provider==Provider::Gemini{tx.send(CloudEvent::Finished(p.provider,Err(Failure::Unavailable))).unwrap();}
            else{tx.send(CloudEvent::Text(p.provider,"Third works.".into())).unwrap();tx.send(CloudEvent::Finished(p.provider,Ok("Third works.".into()))).unwrap();}
            Ok(Some(CloudAttempt::new(||{})))
        },&mut |text|{spoken.push_str(text);Ok(())}).unwrap().unwrap();
        assert_eq!((reply.0,spoken),(Provider::Groq,"Third works.".to_owned()));assert_eq!(attempted,[Provider::ChatGptPlan,Provider::Gemini,Provider::Groq]);
        assert_eq!(router.state(Provider::ChatGptPlan),"quota limited; manage usage and retry");
        let mut next=Vec::new();router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{next.push(p.provider);tx.send(CloudEvent::Finished(p.provider,Ok("".into()))).unwrap();Ok(Some(CloudAttempt::new(||{})))},&mut |_|Ok(())).unwrap();
        assert!(!next.contains(&Provider::ChatGptPlan));router.clear_provider(Provider::ChatGptPlan);assert_eq!(router.state(Provider::ChatGptPlan),"available to try");
    }
    #[test]fn move_provider_preserves_all_configuration_and_survives_reload(){
        let mut settings=race_settings();settings.preferred_provider=Some(Provider::ChatGptPlan);
        let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();
        let before=settings.providers.clone();
        assert!(settings.move_provider(Provider::ChatGptPlan,true));
        for original in before{let current=settings.providers.iter().find(|p|p.provider==original.provider).unwrap();let mut actual=serde_json::to_value(current).unwrap();let mut expected=serde_json::to_value(original).unwrap();actual.as_object_mut().unwrap().remove("priority");expected.as_object_mut().unwrap().remove("priority");assert_eq!(actual,expected);}
        let mut restored:CloudSettings=serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert!(restored.priority_order_customized);let saved_order=restored.provider_order();
        restored.activate_automatic();assert_eq!(restored.provider_order(),saved_order);
        assert!(restored.move_provider(Provider::Gemini,false));
        assert_eq!(restored.ordered()[0].provider,Provider::Groq);
        assert!(!restored.move_provider(Provider::Groq,true));
    }
    #[test]fn chatgpt_plan_partial_output_cannot_jump_to_second_provider(){
        let mut settings=race_settings();let plan=settings.providers.iter_mut().find(|p|p.provider==Provider::ChatGptPlan).unwrap();plan.enabled=true;plan.model="catalog-slug".into();plan.priority=0;
        let router=CloudRouter::default();let mut attempts=Vec::new();let mut spoken=String::new();
        let reply=router.route_stream(&settings,race_limits(),&AtomicBool::new(false),|p,tx|{
            attempts.push(p.provider);tx.send(CloudEvent::Text(p.provider,"Already speaking.".into())).unwrap();tx.send(CloudEvent::Finished(p.provider,Err(Failure::Unavailable))).unwrap();Ok(Some(CloudAttempt::new(||{})))
        },&mut |text|{spoken.push_str(text);Ok(())});
        assert!(reply.is_err());assert_eq!(attempts,[Provider::ChatGptPlan]);assert_eq!(spoken,"Already speaking.");
    }
    #[test]fn chatgpt_responses_body_preserves_full_consent_scoped_context_for_gate_and_conversation(){
        let mut p=ProviderConfig::default_for(Provider::ChatGptPlan,1);p.model="catalog-slug".into();
        let historical=vec![ChatMessage{role:"system",content:"You are a silent conversational turn-taking classifier. Output exactly 0 or 1.".into()},ChatMessage{role:"user",content:"Previous participant said Fenice uses Vulkan.".into()},ChatMessage{role:"assistant",content:"I heard you.".into()},ChatMessage{role:"user",content:"Current participant continued with a correction.".into()}];
        let body=completion_body(&p,&historical,6);assert_eq!(body["model"],"catalog-slug");assert_eq!(body["store"],false);assert_eq!(body["stream"],true);assert_eq!(body["input"][0]["role"],"developer");assert_eq!(body["input"][0]["content"],historical[0].content);assert_eq!(body["input"][1]["content"],historical[1].content);assert_eq!(body["input"][2]["content"],historical[2].content);assert_eq!(body["input"][3]["content"],historical[3].content);
        for k in ["messages","previous_response_id","temperature","max_tokens","max_output_tokens","metadata"]{assert!(body.get(k).is_none());}
        let proper=crate::voice_reply::voice_reply_plan(&[ChatMessage{role:"system",content:"Persona memory from Discord and local Talk.".into()},historical[1].clone(),historical[2].clone(),historical[3].clone()],"A correction");
        let body=completion_body(&p,&proper.messages,proper.max_tokens);assert!(body["input"][0]["content"].as_str().unwrap().contains("Persona memory from Discord and local Talk."));assert_eq!(body["input"].as_array().unwrap().len(),4);
        assert_eq!(p.endpoint().unwrap().as_str(),"https://api.openai.com/v1/responses");
    }
    #[test]fn chatgpt_binary_sse_only_emits_a_completed_exact_digit(){
        use std::{io::{Read,Write},net::TcpListener,thread};
        for (events,expected) in [
            (r#"data: {"type":"response.output_text.delta","delta":"1"}
"#,None),
            ("data: {\"type\":\"response.output_text.delta\",\"delta\":\"1\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"model\":\"catalog-model\"}}\n\n",Some("1")),
            ("data: {\"type\":\"response.output_text.delta\",\"delta\":\"0\"}\n\ndata: {\"type\":\"response.completed\"}\n\n",Some("0")),
            ("data: {\"type\":\"response.output_text.delta\",\"delta\":\"1\"}\n\ndata: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"subscription_sharing_usage_limit_exceeded\"}}}\n\n",None),
            ("data: {\"type\":\"response.output_text.delta\",\"delta\":\"1\"}\n\ndata: [DONE]\n\n",None),
            ("data: {\"type\":\"response.output_text.delta\",\"delta\":\"1.0\"}\n\ndata: {\"type\":\"response.completed\"}\n\n",None),
        ]{
            let listener=TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();let data=events.to_owned();
            let server=thread::spawn(move||{let (mut conn,_)=listener.accept().unwrap();conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();let mut raw=[0u8;4096];let _=conn.read(&mut raw).unwrap();write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len()).unwrap();for part in data.as_bytes().chunks(13){conn.write_all(part).unwrap();}});
            let http=cloud_http().unwrap();let (tx,rx)=mpsc::channel();let _attempt=launch_stream_for(http,http.client.get(format!("http://{address}/synthetic")),Provider::ChatGptPlan,false,true,tx);
            let mut heard=String::new();loop{match rx.recv_timeout(Duration::from_secs(4)).unwrap(){CloudEvent::Text(_,part)=>heard.push_str(&part),CloudEvent::Finished(_,result)=>{assert_eq!(result.ok().as_deref(),expected);break;},_=>{}}}assert_eq!(heard,expected.unwrap_or(""));server.join().unwrap();
        }
    }
    #[test]fn endpoint_changes_are_credential_bound(){
        let mut p=ProviderConfig::default_for(Provider::Custom,1);p.model="model".into();p.account_or_endpoint="https://one.example.com/v1/chat/completions".into();let old=p.key_slot().unwrap();
        p.account_or_endpoint="https://two.example.com/v1/chat/completions".into();assert_ne!(p.key_slot().unwrap(),old);
        p.account_or_endpoint="https://localhost/v1/chat/completions".into();assert!(p.endpoint().is_err());
    }
}
