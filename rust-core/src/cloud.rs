//! Optional user-configured cloud text inference. Local engines remain the
//! default. Credentials belong to exactly one validated origin and never
//! enter prompts, renderer state, error messages or route metadata.
use crate::ChatMessage;
use reqwest::{blocking::Client,redirect::Policy,Url};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,io::{BufRead,BufReader,Read},sync::{Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};

#[derive(Clone,Copy,Debug,Eq,PartialEq,Ord,PartialOrd,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub enum Provider { Gemini,Groq,Cloudflare,OpenRouter,Cohere,OpenAi,Anthropic,Nvidia,Custom }
impl Provider {
    pub fn all()->[Self;9]{[Self::Gemini,Self::Groq,Self::Cloudflare,Self::OpenRouter,Self::Cohere,Self::OpenAi,Self::Anthropic,Self::Nvidia,Self::Custom]}
    pub fn name(self)->&'static str{match self{Self::Gemini=>"Google Gemini",Self::Groq=>"Groq",Self::Cloudflare=>"Cloudflare Workers AI",Self::OpenRouter=>"OpenRouter",Self::Cohere=>"Cohere (evaluation or paid)",Self::OpenAi=>"OpenAI",Self::Anthropic=>"Anthropic Claude",Self::Nvidia=>"NVIDIA NIM",Self::Custom=>"Custom OpenAI-compatible"}}
    pub fn id(self)->&'static str{match self{Self::Gemini=>"gemini",Self::Groq=>"groq",Self::Cloudflare=>"cloudflare",Self::OpenRouter=>"openrouter",Self::Cohere=>"cohere",Self::OpenAi=>"openai",Self::Anthropic=>"anthropic",Self::Nvidia=>"nvidia",Self::Custom=>"custom"}}
    pub fn dev_url(self)->&'static str{match self{Self::Gemini=>"https://aistudio.google.com/apikey",Self::Groq=>"https://console.groq.com/keys",Self::Cloudflare=>"https://dash.cloudflare.com/",Self::OpenRouter=>"https://openrouter.ai/settings/keys",Self::Cohere=>"https://dashboard.cohere.com/api-keys",Self::OpenAi=>"https://platform.openai.com/api-keys",Self::Anthropic=>"https://platform.claude.com/settings/keys",Self::Nvidia=>"https://build.nvidia.com/",Self::Custom=>""}}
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
        let model=match provider{Provider::Gemini=>"gemini-3.5-flash-lite",Provider::Groq=>"openai/gpt-oss-120b",Provider::Cloudflare=>"@cf/google/gemma-4-26b-a4b-it",Provider::OpenRouter=>"openrouter/free",Provider::Cohere=>"command-a-plus-05-2026",Provider::OpenAi=>"gpt-4.1-mini",Provider::Anthropic=>"claude-opus-5-6",Provider::Nvidia=>"",Provider::Custom=>""};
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
            Provider::Custom=>self.account_or_endpoint.trim().to_owned()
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
        Provider::Nvidia|Provider::OpenAi|Provider::Anthropic|Provider::Custom=>false,
    }}
    pub fn eligible(&self,free_only:bool)->bool{
        self.enabled&&self.valid().is_ok()&&if free_only{
            self.free_model()&&(self.provider==Provider::OpenRouter||self.free_account_confirmed)
        }else{(self.free_model()&&(self.provider==Provider::OpenRouter||self.free_account_confirmed))||self.allow_paid}
    }
    pub fn valid(&self)->Result<(),String>{
        if self.model.is_empty()||self.model.len()>160||!self.model.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'/'|b'-'|b'_'|b'.'|b':'|b'@')){return Err("Enter a valid model identifier.".into());}
        if self.priority>100{return Err("Priority must be between 0 and 100.".into());}
        self.endpoint().map(|_|())
    }
}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct CloudSettings{pub cloud_automatic:bool,#[serde(default)] pub preferred_provider:Option<Provider>,pub free_only:bool,pub providers:Vec<ProviderConfig>}
impl Default for CloudSettings{fn default()->Self{Self{cloud_automatic:false,preferred_provider:None,free_only:true,providers:Provider::all().into_iter().enumerate().map(|(i,p)|ProviderConfig::default_for(p,(i+1) as u8)).collect()}}}
impl CloudSettings{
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
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Failure{Quota,QuotaUntil(u64),Auth,Unavailable,Interrupted,Cancelled}
impl Failure{fn cooldown(self)->Duration{match self{Self::Quota=>Duration::from_secs(300),Self::QuotaUntil(seconds)=>Duration::from_secs(seconds.clamp(5,86400)),Self::Auth=>Duration::from_secs(1800),_=>Duration::from_secs(25)}}}
#[derive(Default)]
pub struct CloudRouter { blocked:Mutex<BTreeMap<Provider,(Instant,Failure)>> }
impl CloudRouter{
    pub fn clear(&self){if let Ok(mut blocked)=self.blocked.lock(){blocked.clear();}}
    pub fn state(&self,provider:Provider)->&'static str{
        match self.blocked.lock().ok().and_then(|b|b.get(&provider).copied()).filter(|(until,_)|*until>Instant::now()).map(|(_,f)|f){
            Some(Failure::Quota|Failure::QuotaUntil(_))=>"quota limited",Some(Failure::Auth)=>"authorization or billing rejected",Some(_)=>"temporarily unavailable",None=>"available to try"
        }
    }
    pub fn route<F>(&self,settings:&CloudSettings,cancel:&AtomicBool,mut attempt:F)->Result<Option<(Provider,String)>,String>
    where F:FnMut(&ProviderConfig)->Result<Option<String>,Failure>{
        for config in settings.ordered(){
            if cancel.load(Ordering::Acquire){return Err("Cloud reply cancelled.".into());}
            if self.blocked.lock().is_ok_and(|b|b.get(&config.provider).is_some_and(|(until,_)|*until>Instant::now())){continue;}
            match attempt(config){
                Ok(Some(text))=>return Ok(Some((config.provider,text))),
                Ok(None)=>continue, // no key configured
                Err(Failure::Cancelled)=>return Err("Cloud reply cancelled.".into()),
                Err(Failure::Interrupted)=>return Err("Cloud stream interrupted after output; no duplicate fallback.".into()),
                Err(failure)=>{if let Ok(mut b)=self.blocked.lock(){b.insert(config.provider,(Instant::now()+failure.cooldown(),failure));}}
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
pub fn stream_completion(config:&ProviderConfig,key:&str,messages:&[ChatMessage],max_tokens:usize,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,Failure>{
    if cancel.load(Ordering::Acquire){return Err(Failure::Cancelled);}
    let url=config.endpoint().map_err(|_|Failure::Unavailable)?;
    let client=Client::builder().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(18)).redirect(Policy::none()).build().map_err(|_|Failure::Unavailable)?;
    let mut scoped=messages.to_vec();
    if let Some(first)=scoped.first_mut().filter(|m|m.role=="system"){
        first.content.push_str(&format!("\nCurrent reply is generated using {} model {} for text only. Mention this only when asked.",config.provider.name(),config.model));
    }
    let rows=scoped.iter().map(|m|json!({"role":m.role,"content":m.content})).collect::<Vec<_>>();
    let mut body=json!({"model":config.model,"messages":rows,"stream":true,"max_tokens":max_tokens.min(1024)});
    if config.provider==Provider::OpenAi{body.as_object_mut().unwrap().remove("max_tokens");body["max_completion_tokens"]=json!(max_tokens.min(1024));}
    if config.provider==Provider::Anthropic{
        let system=scoped.iter().filter(|m|m.role=="system").map(|m|m.content.as_str()).collect::<Vec<_>>().join("\n\n");
        body["system"]=json!(system);
        body["messages"]=json!(scoped.iter().filter(|m|matches!(m.role,"user"|"assistant")).map(|m|json!({"role":m.role,"content":m.content})).collect::<Vec<_>>());
    }
    let request=client.post(url);
    let request=if config.provider==Provider::Anthropic{request.header("x-api-key",key).header("anthropic-version","2026-10-21")}else{request.bearer_auth(key)};
    let resp=request.json(&body).send().map_err(|_|Failure::Unavailable)?;
    if !resp.status().is_success(){
        if resp.status().as_u16()==429{
            if let Some(seconds)=resp.headers().get("retry-after").and_then(|v|v.to_str().ok()).and_then(|v|v.parse::<u64>().ok()){return Err(Failure::QuotaUntil(seconds));}
        }
        return Err(http_failure(resp.status().as_u16()));
    }
    decode_sse(BufReader::new(resp.take(4*1024*1024)),config.provider,crate::voice_reply::spoken_request(messages),cancel,emit)
}
fn decode_sse(mut reader:impl BufRead,provider:Provider,spoken:bool,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,Failure>{

    let mut line=String::new();let mut result=String::new();let mut done=false;
    // Buffer only complete spoken sentences, using the same truncation
    // policy as native streaming. Never switch providers after emitting audio.
    let mut tail=crate::voice_reply::SpokenTail::default();
    while !done {
        if cancel.load(Ordering::Acquire){return Err(Failure::Cancelled);}
        line.clear();
        let n=reader.read_line(&mut line).map_err(|_|if result.is_empty(){Failure::Unavailable}else{Failure::Interrupted})?;
        if n==0{break;}
        if n>262144{return Err(if result.is_empty(){Failure::Unavailable}else{Failure::Interrupted});}
        let Some(data)=line.trim().strip_prefix("data:").map(str::trim)else{continue;};
        if data=="[DONE]"{done=true;break;}
        let Ok(value)=serde_json::from_str::<Value>(data)else{continue;};
        if value.get("error").is_some()||value["type"].as_str()==Some("error"){return Err(if result.is_empty(){Failure::Unavailable}else{Failure::Interrupted});}
        let choice=&value["choices"][0];
        let event=value["type"].as_str().unwrap_or("");
        let (delta,finish)=match provider{
            Provider::Cohere=>(if event=="content-delta"{value["delta"]["message"]["content"]["text"].as_str().unwrap_or("")}else{""},if event=="message-end"{Some(value["delta"]["finish_reason"].as_str().unwrap_or("COMPLETE"))}else{None}),
            Provider::Anthropic=>(if event=="content_block_delta"{value["delta"]["text"].as_str().unwrap_or("")}else{""},if event=="message_delta"{value["delta"]["stop_reason"].as_str()}else if event=="message_stop"{Some("end_turn")}else{None}),
            _=>(choice["delta"]["content"].as_str().unwrap_or(""),choice["finish_reason"].as_str())
        };
        if !delta.is_empty(){
            let part=if spoken{tail.push(delta)}else{delta.to_owned()};
            if !part.is_empty(){
                emit(&part).map_err(|_|Failure::Interrupted)?;
                result.push_str(&part);
            }
        }
        if let Some(reason)=finish{
            let part=if spoken{std::mem::take(&mut tail).finish(matches!(reason,"length"|"MAX_TOKENS"|"max_tokens"))}else{String::new()};
            if !part.is_empty(){emit(&part).map_err(|_|Failure::Interrupted)?;result.push_str(&part);}
            done=true;
        }
    }
    if !done{return Err(if result.is_empty(){Failure::Unavailable}else{Failure::Interrupted});}
    if spoken{let part=tail.finish(false);if !part.is_empty(){emit(&part).map_err(|_|Failure::Interrupted)?;result.push_str(&part);}}
    if result.trim().is_empty(){return Err(Failure::Unavailable);}
    Ok(result)
}
#[cfg(test)]
mod tests{
    use super::*;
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
    #[test]fn endpoint_changes_are_credential_bound(){
        let mut p=ProviderConfig::default_for(Provider::Custom,1);p.model="model".into();p.account_or_endpoint="https://one.example.com/v1/chat/completions".into();let old=p.key_slot().unwrap();
        p.account_or_endpoint="https://two.example.com/v1/chat/completions".into();assert_ne!(p.key_slot().unwrap(),old);
        p.account_or_endpoint="https://localhost/v1/chat/completions".into();assert!(p.endpoint().is_err());
    }
}
