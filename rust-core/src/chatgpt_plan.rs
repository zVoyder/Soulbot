//! Sign in with ChatGPT: documented locally hosted client OAuth and Responses API.
//! No ChatGPT browser session, Codex client ID, API key, or private API is used.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::{blocking::{Client, Response}, redirect::Policy, Url};
use ring::signature;
use subtle::ConstantTimeEq;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{io::{Read,Write}, net::TcpListener, time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
use zeroize::Zeroize;

const ISSUER:&str="https://auth.openai.com";
const AUTHORIZE:&str="https://auth.openai.com/api/accounts/authorize";
const TOKEN:&str="https://auth.openai.com/api/accounts/oauth/token";
const DISCOVERY:&str="https://auth.openai.com/.well-known/openid-configuration";
const RESOURCE:&str="https://api.openai.com/v1";
const MODELS:&str="https://api.openai.com/v1/models";
const PLAN_SCOPE:&str="chatgpt.tokens.use.direct";
const SCOPES:&str="openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const MAX_JSON:usize=1024*1024;
const MAX_TOKEN:usize=65536;
const RECONNECT_REFRESH:&str="ChatGPT session expired or was revoked. Reconnect in settings.";
pub const MANAGE_USAGE:&str="https://chatgpt.com/settings/usage";
pub const MANAGE_CONNECTION:&str="https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites";

fn now()->Result<u64,String>{SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs()).map_err(|_|"Check your system clock before signing in.".into())}
fn random(bytes:usize)->Result<Vec<u8>,String>{let mut data=vec![0;bytes];getrandom::fill(&mut data).map_err(|_|"Secure randomness unavailable.")?;Ok(data)}
fn fresh()->Result<String,String>{Ok(URL_SAFE_NO_PAD.encode(random(32)?))}
fn same(a:&str,b:&str)->bool{bool::from(a.as_bytes().ct_eq(b.as_bytes()))}
fn valid_client(id:&str)->bool{id.starts_with("oaiapp_")&&id.len()<=256&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')}
fn safe_token(token:&str)->bool{!token.is_empty()&&token.len()<=MAX_TOKEN&&token.bytes().all(|b|b.is_ascii_graphic())}
pub fn generate_host_id()->Result<String,String>{let mut b=random(16)?;b[6]=(b[6]&0x0f)|0x40;b[8]=(b[8]&0x3f)|0x80;let hex=b.iter().map(|b|format!("{b:02x}")).collect::<String>();Ok(format!("urn:uuid:{}-{}-{}-{}-{}",&hex[..8],&hex[8..12],&hex[12..16],&hex[16..20],&hex[20..]))}
fn valid_host(id:&str)->bool{id.len()==45&&id.starts_with("urn:uuid:")&&id[9..].bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_hexdigit()})}

/// The renderer receives only separate display-only DTOs, never this record.
#[derive(Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub struct Profile{
    pub client_id:String,pub subject:String,pub email:String,pub label:String,
    credentials:Option<Credentials>,pub models:Vec<Model>,pub selected_model:String,
}
#[derive(Serialize,Deserialize)]
struct Credentials{id_token:String,access_token:String,refresh_token:String,scopes:Vec<String>,expires_at:u64,#[serde(default)] earliest_refresh_at:u64}
impl Drop for Credentials{fn drop(&mut self){self.id_token.zeroize();self.access_token.zeroize();self.refresh_token.zeroize();}}
#[derive(Clone,Serialize,Deserialize,Debug,Eq,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Model{pub slug:String,pub display_name:String}
impl Profile{
    pub fn connected(&self)->bool{self.credentials.as_ref().is_some_and(|c|safe_token(&c.access_token)&&safe_token(&c.refresh_token)&&scope_granted(&c.scopes))}
    pub fn plan_permission_missing(&self)->bool{self.credentials.as_ref().is_some_and(|c|safe_token(&c.id_token)&&!scope_granted(&c.scopes))}
    pub fn model_available(&self)->bool{self.models.iter().any(|m|m.slug==self.selected_model)}
    pub fn clear_credentials(&mut self){self.credentials=None;self.models.clear();self.selected_model.clear();}
}
fn scope_granted(scopes:&[String])->bool{[PLAN_SCOPE,"resource.invoke","offline_access"].iter().all(|s|scopes.iter().any(|v|v==s))}

fn http()->Result<Client,String>{Client::builder().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(12)).redirect(Policy::none()).build().map_err(|_|"Could not initialize ChatGPT connection.".into())}
fn json_response(response:Response)->Result<Value,String>{
    let status=response.status();let mut bytes=zeroize::Zeroizing::new(Vec::new());
    response.take(MAX_JSON as u64+1).read_to_end(&mut bytes).map_err(|_|"ChatGPT connection interrupted.")?;
    if bytes.len()>MAX_JSON{return Err("Unexpectedly large ChatGPT response.".into());}
    let value:Value=serde_json::from_slice(&bytes).map_err(|_|"ChatGPT returned an invalid response.")?;
    if status.is_success(){return Ok(value);}
    let error=value["error"].as_str().or_else(||value["error"]["code"].as_str()).unwrap_or_default();
    Err(if matches!(error,"invalid_grant"|"invalid_refresh_token"|"token_expired"|"refresh_token_expired"|"refresh_token_invalidated"|"refresh_token_reused"){RECONNECT_REFRESH}else if matches!(error,"access_denied")||matches!(status.as_u16(),401|403){"ChatGPT authorization denied. Check the selected account and permission in settings."}else if status.as_u16()==429||status.as_u16()==402||error=="subscription_sharing_usage_limit_exceeded"{"ChatGPT plan usage limit reached. Manage usage in ChatGPT settings."}else if error=="subscription_sharing_usage_unavailable"{"ChatGPT service could not check usage; try again later."}else{"ChatGPT service unavailable; try again later."}.into())
}
fn transport<T>(v:Result<T,reqwest::Error>)->Result<T,String>{v.map_err(|_|"ChatGPT connection unavailable; try again later.".into())}

struct Attempt{state:String,nonce:String,verifier:String,redirect:String,client_id:Option<String>}
impl Drop for Attempt{fn drop(&mut self){self.state.zeroize();self.nonce.zeroize();self.verifier.zeroize();}}
impl Attempt{
    fn new(port:u16,profile:Option<&Profile>)->Result<Self,String>{Ok(Self{state:fresh()?,nonce:fresh()?,verifier:fresh()?,redirect:format!("http://127.0.0.1:{port}/auth/callback"),client_id:profile.map(|p|p.client_id.clone())})}
    fn authorize(&self,host:&str,profile:Option<&Profile>)->Result<Url,String>{
        if !valid_host(host){return Err("Invalid local ChatGPT host identifier.".into());}
        if self.client_id.as_deref().is_some_and(|id|!valid_client(id)){return Err("Invalid ChatGPT client registration.".into());}
        let mut u=Url::parse(AUTHORIZE).unwrap();
        let mut q=u.query_pairs_mut();q.append_pair("client_id",self.client_id.as_deref().unwrap_or("dynamic_agent_client"));
        if self.client_id.is_none(){q.append_pair("agent_name_hint","Soulbot");}
        q.append_pair("ext_agent_host_id",host).append_pair("response_type","code").append_pair("redirect_uri",&self.redirect).append_pair("scope",SCOPES).append_pair("resource",RESOURCE).append_pair("state",&self.state).append_pair("nonce",&self.nonce).append_pair("code_challenge_method","S256").append_pair("code_challenge",&URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes())));
        if let Some(p)=profile{if p.client_id==self.client_id.as_deref().unwrap_or_default(){if p.plan_permission_missing(){q.append_pair("prompt","consent");}if !p.email.is_empty(){q.append_pair("login_hint",&p.email);}if let Some(c)=p.credentials.as_ref(){if safe_token(&c.id_token){q.append_pair("id_token_hint",&c.id_token);}}}}
        drop(q);Ok(u)
    }
    fn callback(&self,target:&str)->Result<(String,String),String>{
        if !target.starts_with("/auth/callback?")||target.len()>16384{return Err("Invalid ChatGPT callback.".into());}
        let u=Url::parse(&format!("http://127.0.0.1{target}")).map_err(|_|"Invalid ChatGPT callback.")?;
        let one=|key:&str|->Result<Option<String>,String>{let values=u.query_pairs().filter(|(k,_)|k==key).map(|(_,v)|v.into_owned()).collect::<Vec<_>>();if values.len()>1{Err("Invalid duplicate ChatGPT callback field.".into())}else{Ok(values.into_iter().next())}};
        if !one("state")?.as_deref().is_some_and(|s|same(s,&self.state)){return Err("Invalid ChatGPT callback state.".into());}
        if one("error")?.is_some(){return Err("ChatGPT sign-in cancelled or permission declined.".into());}
        let supplied=one("client_id")?;
        let id=match self.client_id.as_ref(){Some(id)=>{if supplied.as_ref().is_some_and(|s|s!=id){return Err("ChatGPT registration mismatch.".into());}id.clone()},None=>supplied.ok_or("ChatGPT did not issue a client registration.")?};
        if !valid_client(&id){return Err("Invalid issued ChatGPT client identifier.".into());}
        let code=one("code")?.filter(|s|safe_token(s)).ok_or("Missing ChatGPT authorization code.")?;
        Ok((id,code))
    }
}

fn receive_callback(listener:&TcpListener,attempt:&Attempt)->Result<(String,String),String>{
    listener.set_nonblocking(true).map_err(|_|"Could not prepare local sign-in callback.")?;let until=Instant::now()+Duration::from_secs(180);
    while Instant::now()<until{
        match listener.accept(){
            Ok((mut sock,_))=>{
                let _=sock.set_nonblocking(false);let _=sock.set_read_timeout(Some(Duration::from_millis(800)));let _=sock.set_write_timeout(Some(Duration::from_secs(1)));
                let mut bytes=Vec::new();let mut block=[0u8;1024];
                while bytes.len()<32768{match sock.read(&mut block){Ok(n) if n>0=>{bytes.extend_from_slice(&block[..n]);if bytes.windows(4).any(|w|w==b"\r\n\r\n"){break;}},_=>break}}
                let received=std::str::from_utf8(&bytes).ok().and_then(|raw|{let mut lines=raw.lines();let first=lines.next()?;let mut parts=first.split_whitespace();if parts.next()? != "GET"{return None;}let target=parts.next()?;if !lines.any(|l|l.eq_ignore_ascii_case(&format!("Host: 127.0.0.1:{}",listener.local_addr().ok().map(|a|a.port()).unwrap_or(0)))){return None;}Some(target)});
                let result=received.filter(|t|t.starts_with("/auth/callback?")).map(|t|attempt.callback(t));
                let valid=matches!(result,Some(Ok(_)));let msg=if valid{"Sign-in received. Return to Soulbot to finish connecting."}else{"Sign-in callback not accepted. Return to Soulbot."};let status=if valid{"200 OK"}else{"400 Bad Request"};
                let _=write!(sock,"HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{msg}",msg.len());
                match result{Some(Ok(credentials))=>return Ok(credentials),Some(Err(e)) if e.contains("cancelled or permission declined")=>return Err(e),_=>{}}
            },Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>std::thread::sleep(Duration::from_millis(30)),Err(_)=>return Err("Local sign-in callback failed.".into())
        }
    }Err("ChatGPT sign-in timed out. Try again when ready.".into())
}

fn decode(part:&str)->Result<Vec<u8>,String>{URL_SAFE_NO_PAD.decode(part).map_err(|_|"Invalid ChatGPT ID token encoding.".into())}
fn validate_identity(raw:&str,jwks:&Value,client:&str,nonce:&str,clock:u64)->Result<(String,String),String>{
    let invalid=||"ChatGPT ID token could not be verified.".to_owned();
    if !safe_token(raw){return Err(invalid());}
    let segments=raw.split('.').collect::<Vec<_>>();if segments.len()!=3{return Err(invalid());}
    let header:Value=serde_json::from_slice(&decode(segments[0])?).map_err(|_|invalid())?;
    if header["alg"]!="RS256"||header.get("crit").is_some(){return Err(invalid());}
    let kid=header["kid"].as_str().filter(|s|!s.is_empty()).ok_or_else(invalid)?;
    let keys=jwks["keys"].as_array().ok_or_else(invalid)?.iter().filter(|k|k["kid"]==kid).collect::<Vec<_>>();
    if keys.len()!=1{return Err(invalid());}let k=keys[0];
    if k["kty"]!="RSA"||k["alg"].as_str().is_some_and(|a|a!="RS256")||k["use"].as_str().is_some_and(|u|u!="sig"){return Err(invalid());}
    let n=decode(k["n"].as_str().ok_or_else(invalid)?)?;let e=decode(k["e"].as_str().ok_or_else(invalid)?)?;
    let signed=format!("{}.{}",segments[0],segments[1]);
    signature::RsaPublicKeyComponents{n:&n,e:&e}.verify(&signature::RSA_PKCS1_2048_8192_SHA256,signed.as_bytes(),&decode(segments[2])?).map_err(|_|invalid())?;
    let claims:Value=serde_json::from_slice(&decode(segments[1])?).map_err(|_|invalid())?;
    let aud=&claims["aud"];
    let audience=aud.as_str()==Some(client)||aud.as_array().is_some_and(|a|a.iter().any(|v|v.as_str()==Some(client))&&(a.len()==1||claims["azp"]==client));
    if claims["iss"]!=ISSUER||!audience||!claims["nonce"].as_str().is_some_and(|s|same(s,nonce))||!claims["exp"].as_u64().is_some_and(|v|v>=clock.saturating_sub(5))||!claims["iat"].as_u64().is_some_and(|v|v<=clock+5)||claims["nbf"].as_u64().is_some_and(|v|v>clock+5){return Err(invalid());}
    if claims.get("sid").is_some()&&!claims["sid"].as_str().is_some_and(|s|!s.trim().is_empty()){return Err(invalid());}
    let sub=claims["sub"].as_str().filter(|s|!s.trim().is_empty()&&s.len()<=512).ok_or_else(invalid)?.to_owned();let email=claims["email"].as_str().filter(|s|s.len()<=320&&!s.chars().any(|c|c.is_control())).unwrap_or("").to_owned();Ok((sub,email))
}
fn discovery(client:&Client)->Result<Value,String>{let d=json_response(transport(client.get(DISCOVERY).send())?)?;if d["issuer"]!=ISSUER||d["authorization_endpoint"]!=AUTHORIZE||d["token_endpoint"]!=TOKEN{return Err("Unexpected ChatGPT authorization configuration.".into());}Ok(d)}
fn official_auth_url(value:&Value)->Result<Url,String>{let u=Url::parse(value.as_str().ok_or("Missing ChatGPT authorization URL.")?).map_err(|_|"Invalid ChatGPT authorization URL.")?;if u.scheme()!="https"||u.host_str()!=Some("auth.openai.com")||u.port().is_some()||!u.username().is_empty()||u.password().is_some()||u.query().is_some()||u.fragment().is_some(){return Err("Unexpected ChatGPT authorization origin.".into());}Ok(u)}
fn parse_credentials(value:&Value,retained_id:&str,retained_refresh:&str,retained_scopes:&[String])->Result<Credentials,String>{
    let required=|v:&Value,key:&str|v[key].as_str().filter(|s|safe_token(s)).map(str::to_owned).ok_or_else(||"Missing required ChatGPT credential.".to_owned());
    let access_token=required(value,"access_token")?;
    if !value["token_type"].as_str().is_some_and(|v|v.eq_ignore_ascii_case("Bearer")){return Err("Unexpected ChatGPT credential type.".into());}
    let refresh_token=value["refresh_token"].as_str().filter(|s|safe_token(s)).unwrap_or(retained_refresh);if !safe_token(refresh_token){return Err("ChatGPT refresh permission not granted.".into());}
    let id_token=value["id_token"].as_str().filter(|s|safe_token(s)).unwrap_or(retained_id);if !safe_token(id_token){return Err("Missing ChatGPT identity token.".into());}
    let scopes=value["scope"].as_str().map(|s|s.split_ascii_whitespace().map(str::to_owned).collect()).unwrap_or_else(||retained_scopes.to_vec());
    if !scope_granted(&scopes){return Err("ChatGPT plan usage permission was not granted.".into());}
    let ttl=value["expires_in"].as_u64().filter(|v|*v>0&&*v<=86400).ok_or("Invalid ChatGPT access-token expiry.")?;
    let expires_at=now()?.saturating_add(ttl);let earliest_refresh_at=value["earliest_refresh_at"].as_u64().unwrap_or(0).min(expires_at);
    Ok(Credentials{id_token:id_token.into(),access_token,refresh_token:refresh_token.into(),scopes,expires_at,earliest_refresh_at})
}

/// Runs a single user-initiated browser authorization attempt. Browser opener must
/// open the system browser and never log the URL (it may contain an ID-token hint).
pub fn sign_in(host:&str,previous:Option<&Profile>,pending_client:Option<&str>,open_browser:impl FnOnce(&str)->Result<(),String>,mut on_registration:impl FnMut(&str)->Result<(),String>)->Result<Profile,String>{
    let listener=TcpListener::bind("127.0.0.1:0").map_err(|_|"Could not start ChatGPT sign-in callback.")?;
    let mut attempt=Attempt::new(listener.local_addr().map_err(|_|"Local callback unavailable.")?.port(),previous)?;
    if previous.is_none(){if let Some(id)=pending_client{if !valid_client(id){return Err("Invalid pending ChatGPT client registration.".into());}attempt.client_id=Some(id.into());}}
    open_browser(attempt.authorize(host,previous)?.as_str())?;
    let (client_id,code)=receive_callback(&listener,&attempt)?;let code=zeroize::Zeroizing::new(code);
    if previous.is_none(){on_registration(&client_id)?;}
    let client=http()?;let values=json_response(transport(client.post(TOKEN).form(&[("grant_type","authorization_code"),("client_id",&client_id),("code",&code),("code_verifier",&attempt.verifier),("redirect_uri",&attempt.redirect),("resource",RESOURCE)]).send())?)?;
    let id=values["id_token"].as_str().filter(|s|safe_token(s)).ok_or("Missing ChatGPT identity token.")?;
    let config=discovery(&client)?;let jwks=json_response(transport(client.get(official_auth_url(&config["jwks_uri"])?).send())?)?;
    let (subject,email)=validate_identity(id,&jwks,&client_id,&attempt.nonce,now()?)?;
    let granted:Vec<String>=values["scope"].as_str().unwrap_or_default().split_ascii_whitespace().map(str::to_owned).collect();
    // Identity-only authorization is retained, but no access or refresh token
    // is available to inference until the user expressly grants plan use.
    let credentials=if scope_granted(&granted){parse_credentials(&values,"","",&[])?}else{Credentials{id_token:id.into(),access_token:String::new(),refresh_token:String::new(),scopes:granted,expires_at:0,earliest_refresh_at:0}};
    if previous.is_some_and(|p|p.subject!=subject||p.client_id!=client_id){return Err("The selected ChatGPT account did not match this saved connection.".into());}
    Ok(Profile{client_id,subject,email,label:previous.map(|p|p.label.clone()).unwrap_or_default(),credentials:Some(credentials),models:Vec::new(),selected_model:previous.map(|p|p.selected_model.clone()).unwrap_or_default()})
}

/// Call only under a per-account mutex. A rotating refresh token is returned
/// to the caller in this record and must be persisted before issuing inference.
pub fn access_token(profile:&mut Profile)->Result<(zeroize::Zeroizing<String>,bool),String>{
    let current=profile.credentials.as_ref().filter(|c|scope_granted(&c.scopes)).ok_or("Connect ChatGPT and enable plan usage first.")?;
    let clock=now()?;if current.expires_at>clock.saturating_add(120)||(current.expires_at>clock&&clock<current.earliest_refresh_at){return Ok((zeroize::Zeroizing::new(current.access_token.clone()),false));}
    let client=http()?;
    let result=json_response(transport(client.post(TOKEN).form(&[("grant_type","refresh_token"),("client_id",&profile.client_id),("refresh_token",&current.refresh_token),("resource",RESOURCE)]).send())?);
    let value=match result{Ok(value)=>value,Err(e) if e==RECONNECT_REFRESH=>{profile.clear_credentials();return Err(e);},Err(e)=>return Err(e)};
    // The documented refresh response rotates the token. Never continue with
    // an omitted replacement because its previous value may already be invalid.
    if !value["refresh_token"].as_str().is_some_and(safe_token){profile.clear_credentials();return Err(RECONNECT_REFRESH.into());}
    // Preserve the already-verified ID token as the hint. Do not trust a new
    // unvalidated ID token returned with refresh; the existing identity stays fixed.
    let mut next=parse_credentials(&value,&current.id_token,&current.refresh_token,&current.scopes)?;next.id_token.zeroize();next.id_token=current.id_token.clone();
    let access=zeroize::Zeroizing::new(next.access_token.clone());profile.credentials=Some(next);Ok((access,true))
}
fn parse_models(value:&Value)->Result<Vec<Model>,String>{let rows=value["models"].as_array().ok_or("Invalid ChatGPT model catalog.")?;let mut models=Vec::new();for row in rows.iter().filter(|r|r["visibility"]=="list").take(128){if let (Some(slug),Some(name))=(row["slug"].as_str(),row["display_name"].as_str()){if !slug.is_empty()&&slug.len()<=160&&slug.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b':'|b'/'))&&!name.is_empty()&&name.len()<=160&&!name.chars().any(|c|c.is_control())&&!models.iter().any(|m:&Model|m.slug==slug){models.push(Model{slug:slug.into(),display_name:name.into()});}}}Ok(models)}
pub fn list_models(token:&str)->Result<Vec<Model>,String>{let client=http()?;let value=json_response(transport(client.get(MODELS).bearer_auth(token).send())?)?;parse_models(&value)}
pub fn revoke(profile:&Profile)->Result<(),String>{
    let Some(c)=profile.credentials.as_ref().filter(|c|safe_token(&c.refresh_token))else{return Ok(());};let client=http()?;let config=discovery(&client)?;let url=official_auth_url(&config["revocation_endpoint"])?;
    for attempt in 0..2{
        match client.post(url.clone()).form(&[("token",c.refresh_token.as_str()),("token_type_hint","refresh_token"),("client_id",profile.client_id.as_str())]).send(){
            Ok(response) if response.status().as_u16()==200=>return Ok(()),
            Ok(response) if response.status().is_server_error()&&attempt==0=>{},
            Err(_) if attempt==0=>{},_=>break,
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err("Remote ChatGPT revocation not confirmed. Disconnect Soulbot in ChatGPT settings.".into())
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn registration_uses_official_browser_pkce_and_stable_host(){let host=generate_host_id().unwrap();assert!(valid_host(&host));let a=Attempt::new(1455,None).unwrap();let u=a.authorize(&host,None).unwrap();let q=u.query_pairs().collect::<std::collections::BTreeMap<_,_>>();assert_eq!(u.host_str(),Some("auth.openai.com"));assert_eq!(q["client_id"],"dynamic_agent_client");assert_eq!(q["agent_name_hint"],"Soulbot");assert_eq!(q["ext_agent_host_id"],host);assert_eq!(q["redirect_uri"],"http://127.0.0.1:1455/auth/callback");assert_eq!(q["code_challenge"],URL_SAFE_NO_PAD.encode(Sha256::digest(a.verifier.as_bytes())));assert!(q["scope"].contains(PLAN_SCOPE));assert!(!q.contains_key("client_secret"));}
    #[test]fn callback_rejects_mismatches_and_duplicates(){let a=Attempt::new(1455,None).unwrap();let url=format!("/auth/callback?state={}&code=abc&client_id=oaiapp_valid",a.state);assert_eq!(a.callback(&url).unwrap(),("oaiapp_valid".into(),"abc".into()));assert!(a.callback(&format!("{url}&state=duplicate")).is_err());assert!(a.callback("/auth/callback?state=bad&code=x&client_id=oaiapp_valid").is_err());assert!(a.callback(&format!("/auth/callback?state={}&code=x&client_id=dynamic_agent_client",a.state)).is_err());}
    #[test]fn models_use_catalog_order_visibility_and_slug(){let value=serde_json::json!({"models":[{"slug":"shown","display_name":"Shown","visibility":"list"},{"slug":"hidden","display_name":"Hidden","visibility":"hidden"},{"slug":"shown","display_name":"Duplicate","visibility":"list"},{"slug":"next","display_name":"Next","visibility":"list"}]});let models=parse_models(&value).unwrap();assert_eq!(models.iter().map(|m|m.slug.as_str()).collect::<Vec<_>>(),["shown","next"]);}
    #[test]fn identity_only_and_bad_scope_cannot_authorize_inference(){let mut v=serde_json::json!({"id_token":"id","access_token":"access","refresh_token":"refresh","token_type":"Bearer","expires_in":3600,"scope":"openid email profile"});assert!(parse_credentials(&v,"","",&[]).is_err());v["scope"]=serde_json::json!(SCOPES);assert!(parse_credentials(&v,"","",&[]).is_ok());}
    #[test]fn real_rsa_id_token_signature_and_issuer_audience_expiry_nonce_are_verified(){
        let token=include_str!("../tests/fixtures/synthetic_siwc_id.jwt").trim();let jwks:Value=serde_json::from_str(include_str!("../tests/fixtures/synthetic_siwc_jwks.json")).unwrap();
        assert_eq!(validate_identity(token,&jwks,"oaiapp_fixture","fixture_nonce",2000000100).unwrap(),("synthetic_subject".into(),"fixture@example.invalid".into()));
        assert!(validate_identity(token,&jwks,"oaiapp_other","fixture_nonce",2000000100).is_err());assert!(validate_identity(token,&jwks,"oaiapp_fixture","wrong_nonce",2000000100).is_err());assert!(validate_identity(token,&jwks,"oaiapp_fixture","fixture_nonce",2000003700).is_err());assert!(validate_identity(token,&jwks,"oaiapp_fixture","fixture_nonce",1999999990).is_err());
        let mut segments=token.split('.').map(str::to_owned).collect::<Vec<_>>();let mut claims:Value=serde_json::from_slice(&decode(&segments[1]).unwrap()).unwrap();claims["iss"]=serde_json::json!("https://evil.example");segments[1]=URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());assert!(validate_identity(&segments.join("."),&jwks,"oaiapp_fixture","fixture_nonce",2000000100).is_err());
        let mut duplicate=jwks.clone();duplicate["keys"].as_array_mut().unwrap().push(jwks["keys"][0].clone());assert!(validate_identity(token,&duplicate,"oaiapp_fixture","fixture_nonce",2000000100).is_err());
    }
    #[test]fn local_callback_rejects_bad_state_before_accepting_real_attempt(){
        use std::{net::TcpStream,thread};
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();let address=listener.local_addr().unwrap();let attempt=Attempt::new(address.port(),None).unwrap();let state=attempt.state.clone();
        let browser=thread::spawn(move||{for (state,status) in [("wrong".to_owned(),"400"),(state,"200")]{let mut socket=TcpStream::connect(address).unwrap();socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();write!(socket,"GET /auth/callback?state={state}&code=synthetic_code&client_id=oaiapp_fixture HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n").unwrap();let mut body=String::new();socket.read_to_string(&mut body).unwrap();assert!(body.starts_with(&format!("HTTP/1.1 {status}")));assert!(!body.contains("synthetic_code"));}});
        assert_eq!(receive_callback(&listener,&attempt).unwrap(),("oaiapp_fixture".into(),"synthetic_code".into()));browser.join().unwrap();
    }
    #[test]fn identity_only_reconsent_uses_saved_client_and_prompt_consent_only_when_needed(){
        let p=Profile{client_id:"oaiapp_fixture".into(),subject:"synthetic".into(),email:"fixture@example.invalid".into(),label:"Connection 1".into(),credentials:Some(Credentials{id_token:"verified-fixture".into(),access_token:String::new(),refresh_token:String::new(),scopes:vec!["openid".into()],expires_at:0,earliest_refresh_at:0}),models:Vec::new(),selected_model:String::new()};
        assert!(p.plan_permission_missing());assert!(!p.connected());let a=Attempt::new(1455,Some(&p)).unwrap();let u=a.authorize(&generate_host_id().unwrap(),Some(&p)).unwrap();let q=u.query_pairs().collect::<std::collections::BTreeMap<_,_>>();assert_eq!(q["client_id"],"oaiapp_fixture");assert_eq!(q["prompt"],"consent");assert!(!q.contains_key("agent_name_hint"));
    }
    #[test]fn rejects_untrusted_jwks_or_revocation_origin(){assert!(official_auth_url(&serde_json::json!("https://evil.example/.well-known/keys")).is_err());assert!(official_auth_url(&serde_json::json!("https://auth.openai.com.evil.example/key")).is_err());assert!(official_auth_url(&serde_json::json!("https://auth.openai.com/.well-known/jwks.json")).is_ok());}
}
