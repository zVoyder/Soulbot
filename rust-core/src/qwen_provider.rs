//! Managed Qwen subprocess transport. Never resolves a remote model or spawns a shell.
use crate::validate_wave;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    fs, io::{Read, Write}, path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Mutex, TryLockError},
    thread, time::{Duration, Instant},
};

pub const SPEAKERS: &[&str] = &["Vivian","Serena","Uncle_Fu","Dylan","Eric","Ryan","Aiden","Ono_Anna","Sohee"];
pub const TTS_LANGUAGES: &[&str] = &["Chinese","English","Japanese","Korean","German","French","Russian","Portuguese","Spanish","Italian"];
pub const EXTRA_ASR_LANGUAGES: &[&str] = &["Cantonese","Arabic","Indonesian","Thai","Vietnamese","Turkish","Hindi","Malay",
    "Dutch","Swedish","Danish","Finnish","Polish","Czech","Filipino","Persian","Greek","Hungarian","Macedonian","Romanian"];
const REQUEST_MAX: usize = 2_100_000;
const RESPONSE_MAX: usize = 7_000_000;
const WAV_MAX: usize = 4_000_044;
const POLL: Duration = Duration::from_millis(12);

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Kind { Asr, Tts }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Profile { Compact, Quality, Clone }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Device { Cpu, Cuda }
#[derive(Clone,Debug)]
pub struct WorkerConfig {
    pub kind: Kind, pub profile: Profile, pub device: Device,
    pub python: PathBuf, pub script: PathBuf, pub model: PathBuf, pub cache: PathBuf,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Error { NotInstalled, InvalidInput, Cancelled, Timeout, Transport, ProviderFailed }
impl std::fmt::Display for Error {
    fn fmt(&self, f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        f.write_str(match self {
            Self::NotInstalled=>"Install and verify the local speech package first.",
            Self::InvalidInput=>"This local speech request is invalid.",
            Self::Cancelled=>"Local speech request cancelled.",
            Self::Timeout=>"Local speech worker did not reply in time.",
            Self::Transport=>"Local speech worker sent an invalid response.",
            Self::ProviderFailed=>"Local speech provider could not process this request.",
        })
    }
}
impl std::error::Error for Error {}
type Reply=Result<Value,Error>;
struct Pipes { child:Child, input:mpsc::SyncSender<Vec<u8>>, output:mpsc::Receiver<Reply> }
impl Drop for Pipes {
    fn drop(&mut self) { let _=self.child.kill(); let _=self.child.wait(); }
}

fn safe(p:&Path,file:bool)->bool {
    if !p.is_absolute() || p.components().any(|c| matches!(c,Component::ParentDir|Component::CurDir)){return false}
    #[cfg(windows)]
    if !matches!(p.components().next(),Some(Component::Prefix(pre)) if
        matches!(pre.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_))){return false}
    let Ok(meta)=fs::symlink_metadata(p) else{return false};
    if (file && !meta.is_file()) || (!file && !meta.is_dir()){return false}
    p.ancestors().filter(|a|a.file_name().is_some()).all(|a|{
        let Ok(m)=fs::symlink_metadata(a) else{return false};
        #[cfg(windows)]
        {use std::os::windows::fs::MetadataExt; if m.file_attributes()&0x400!=0{return false}}
        !m.file_type().is_symlink()
    })
}
impl WorkerConfig {
    fn validate(&self)->Result<(),Error>{
        if safe(&self.python,true)&&safe(&self.script,true)&&safe(&self.model,false)&&safe(&self.cache,false)
        {Ok(())}else{Err(Error::NotInstalled)}
    }
}
fn read_frame(r:&mut impl Read)->Reply {
    let mut prefix=[0;4]; r.read_exact(&mut prefix).map_err(|_|Error::Transport)?;
    let size=u32::from_le_bytes(prefix) as usize;
    if !(1..=RESPONSE_MAX).contains(&size){return Err(Error::Transport)}
    let mut bytes=vec![0;size]; r.read_exact(&mut bytes).map_err(|_|Error::Transport)?;
    serde_json::from_slice(&bytes).map_err(|_|Error::Transport)
}
impl Pipes {
    fn spawn(c:&WorkerConfig)->Result<Self,Error>{
        c.validate()?;
        let mut cmd=Command::new(&c.python);
        cmd.args(["-I","-u","-B"]).arg(&c.script)
            .args(["--kind",if c.kind==Kind::Asr{"asr"}else{"tts"}])
            .args(["--profile",match c.profile{Profile::Quality=>"1.7b",Profile::Compact=>"0.6b",Profile::Clone=>"1.7b-base"}])
            .args(["--device",if c.device==Device::Cuda{"cuda"}else{"cpu"}])
            .arg("--model-dir").arg(&c.model).current_dir(&c.cache).env_clear()
            .env("HF_HUB_OFFLINE","1").env("TRANSFORMERS_OFFLINE","1").env("HF_HUB_DISABLE_TELEMETRY","1")
            .env("HF_HUB_DISABLE_IMPLICIT_TOKEN","1").env("HF_HOME",&c.cache).env("TORCH_HOME",&c.cache)
            .env("TMP",&c.cache).env("TEMP",&c.cache).env("TMPDIR",&c.cache)
            .env("HOME",&c.cache).env("USERPROFILE",&c.cache)
            .env("USERNAME","soulbot-runtime").env("LOGNAME","soulbot-runtime")
            .env("TORCHINDUCTOR_CACHE_DIR",c.cache.join("inductor"))
            .env("TORCH_EXTENSIONS_DIR",c.cache.join("torch-extensions"))
            .env("NUMBA_CACHE_DIR",c.cache.join("numba"))
            .env("OMP_NUM_THREADS","4").env("MKL_NUM_THREADS","4")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
            for key in ["SystemRoot","WINDIR"] {if let Some(v)=std::env::var_os(key){cmd.env(key,v);}}
        }
        let mut child=crate::owned_worker::spawn(&mut cmd).map_err(|_|Error::NotInstalled)?;
        let mut stdin=child.stdin.take().expect("piped stdin");
        let mut stdout=child.stdout.take().expect("piped stdout");
        let (input,inbox)=mpsc::sync_channel::<Vec<u8>>(1);
        let (outbox,output)=mpsc::sync_channel(1);
        let pipes=Self{child,input,output};
        thread::Builder::new().name("qwen-write".into()).spawn(move||{
            while let Ok(bytes)=inbox.recv(){
                if stdin.write_all(&(bytes.len() as u32).to_le_bytes()).and_then(|_|stdin.write_all(&bytes))
                    .and_then(|_|stdin.flush()).is_err(){break}
            }
        }).map_err(|_|Error::Transport)?;
        thread::Builder::new().name("qwen-read".into()).spawn(move||{
            loop {
                let res=read_frame(&mut stdout); let bad=res.is_err();
                if outbox.send(res).is_err()||bad{break}
            }
        }).map_err(|_|Error::Transport)?;
        Ok(pipes)
    }
}

struct State { generation:u64, pipes:Option<Pipes> }
pub struct QwenSpeechWorker { config:WorkerConfig, state:Mutex<State>, stopped:AtomicBool, budget:Duration,asr_context:AtomicBool }
impl QwenSpeechWorker {
    /// Call with paths resolved from independently hash-verified managed packages only.
    pub fn new(config:WorkerConfig)->Result<Self,Error> { Self::with_budget(config,Duration::from_secs(120)) }
    pub fn with_budget(config:WorkerConfig,budget:Duration)->Result<Self,Error> {
        config.validate()?;
        if budget.is_zero() || budget>Duration::from_secs(300){return Err(Error::InvalidInput)}
        Ok(Self{config,state:Mutex::new(State{generation:0,pipes:None}),stopped:AtomicBool::new(false),budget,asr_context:AtomicBool::new(false)})
    }
    pub fn warm(&self, cancel:&AtomicBool)->Result<(),Error> {
        self.call(json!({"op":"warm"}),cancel,|v| if v.get("ready").and_then(Value::as_bool)==Some(true){
            self.asr_context.store(v.get("asr_context").and_then(Value::as_bool)==Some(true),Ordering::Release);Ok(())
        }else{Err(Error::Transport)})
    }
    pub fn transcribe(&self,wav:&[u8],lang:Option<&str>,cancel:&AtomicBool)->Result<String,Error>{
        self.transcribe_with_hints(wav,lang,&[],cancel)
    }
    pub fn transcribe_with_hints(&self,wav:&[u8],lang:Option<&str>,hints:&[String],cancel:&AtomicBool)->Result<String,Error>{
        let info=validate_wave(wav).map_err(|_|Error::InvalidInput)?;
        if self.config.kind!=Kind::Asr || info.channels!=1 || info.sample_rate!=16_000 || !(320..=480_000).contains(&info.frames)
            || lang.is_some_and(|s|!TTS_LANGUAGES.contains(&s)&&!EXTRA_ASR_LANGUAGES.contains(&s)){return Err(Error::InvalidInput)}
        let mut request=json!({"op":"transcribe","audio":STANDARD.encode(wav),"language":lang});
        if self.asr_context.load(Ordering::Acquire){
            if let Some(context)=crate::asr_context::prompt(hints){request["context"]=json!(context);}
        }
        self.call(request,cancel,|v|{
            let text=v.get("transcript").and_then(Value::as_str).ok_or(Error::Transport)?;
            if text.chars().count()>4000||text.contains('\0'){return Err(Error::Transport)}
            Ok(text.trim().to_owned())
        })
    }
    pub fn synthesize(&self,text:&str,lang:&str,speaker:&str,style:Option<&str>,cancel:&AtomicBool)->Result<Vec<u8>,Error>{
        let spoken=crate::talk::normalize_spoken_text(text);let text=spoken.as_str();
        if self.config.kind!=Kind::Tts || self.config.profile==Profile::Clone || (lang!="Auto"&&!TTS_LANGUAGES.contains(&lang)) || !SPEAKERS.contains(&speaker) || !sized_text(text,800)
            || style.is_some_and(|s|self.config.profile!=Profile::Quality || !sized_text(s,160)){return Err(Error::InvalidInput)}
        self.call(json!({"op":"synthesize","text":text,"language":lang,"speaker":speaker,"instruct":style}),cancel,|v|{
            let wav=v.get("wav").and_then(Value::as_str).ok_or(Error::Transport)?;
            if wav.len()>WAV_MAX.div_ceil(3)*4{return Err(Error::Transport)}
            let bytes=STANDARD.decode(wav).map_err(|_|Error::Transport)?;
            if bytes.len()>WAV_MAX||validate_wave(&bytes).map_err(|_|Error::Transport)?.channels!=1{return Err(Error::Transport)}
            Ok(bytes)
        })
    }
    /// Consented local reference; caller owns enrollment, storage, and consent.
    /// No path, URL, remote service, or arbitrary speaker identity reaches the worker.
    pub fn synthesize_clone(&self,text:&str,lang:&str,reference:&[u8],transcript:Option<&str>,cancel:&AtomicBool)->Result<Vec<u8>,Error>{
        let spoken=crate::talk::normalize_spoken_text(text);let text=spoken.as_str();
        let format=validate_wave(reference).map_err(|_|Error::InvalidInput)?;
        if self.config.kind!=Kind::Tts||self.config.profile!=Profile::Clone||
            (lang!="Auto"&&!TTS_LANGUAGES.contains(&lang))||!sized_text(text,800)||
            !matches!(format.sample_rate,16000|24000)||format.channels!=1||
            !(3*format.sample_rate as usize..=30*format.sample_rate as usize).contains(&format.frames)||
            reference.len()>1_500_000||transcript.is_some_and(|s|!sized_text(s,1500)){
                return Err(Error::InvalidInput)
        }
        self.call(json!({"op":"clone_synthesize","text":text,"language":lang,
            "reference":STANDARD.encode(reference),"transcript":transcript}),cancel,|v|{
            let wav=v.get("wav").and_then(Value::as_str).ok_or(Error::Transport)?;
            if wav.len()>WAV_MAX.div_ceil(3)*4{return Err(Error::Transport)}
            let bytes=STANDARD.decode(wav).map_err(|_|Error::Transport)?;
            if bytes.len()>WAV_MAX||validate_wave(&bytes).map_err(|_|Error::Transport)?.channels!=1{return Err(Error::Transport)}
            Ok(bytes)
        })
    }
    /// Permanently close this session. An active IPC call stops at the next poll.
    pub fn stop(&self){
        self.stopped.store(true,Ordering::Release);
        if let Ok(mut s)=self.state.try_lock(){s.pipes.take();}
    }
    fn active(&self,c:&AtomicBool)->Result<(),Error>{
        if self.stopped.load(Ordering::Acquire)||c.load(Ordering::Acquire){Err(Error::Cancelled)}else{Ok(())}
    }
    fn call<T>(&self,mut message:Value,c:&AtomicBool,parse:impl FnOnce(Value)->Result<T,Error>)->Result<T,Error>{
        let deadline=Instant::now()+self.budget;
        let mut state=loop{
            self.active(c)?;
            if Instant::now()>=deadline{return Err(Error::Timeout)}
            match self.state.try_lock(){Ok(s)=>break s,Err(TryLockError::WouldBlock)=>thread::sleep(POLL),Err(_)=>return Err(Error::Transport)}
        };
        let result=(||{
            self.active(c)?;
            let gen=state.generation.checked_add(1).filter(|v|*v<(1<<53)).ok_or(Error::Transport)?;
            state.generation=gen;
            let id=format!("qwen-{gen}");
            message["version"]=json!(1);
            message["generation"]=json!(gen);
            message["request_id"]=json!(id);
            let bytes=serde_json::to_vec(&message).map_err(|_|Error::InvalidInput)?;
            if bytes.len()>REQUEST_MAX{return Err(Error::InvalidInput)}
            if state.pipes.is_none(){state.pipes=Some(Pipes::spawn(&self.config)?)}
            let p=state.pipes.as_ref().expect("present above");
            p.input.try_send(bytes).map_err(|_|Error::Transport)?;
            let reply=loop{
                self.active(c)?;
                let left=deadline.saturating_duration_since(Instant::now());
                if left.is_zero(){return Err(Error::Timeout)}
                match p.output.recv_timeout(left.min(POLL)){
                    Ok(r)=>break r?,Err(mpsc::RecvTimeoutError::Timeout)=>continue,Err(_)=>return Err(Error::Transport),
                }
            };
            if reply.get("version").and_then(Value::as_u64)!=Some(1)
                || reply.get("generation").and_then(Value::as_u64)!=Some(gen)
                || reply.get("request_id").and_then(Value::as_str)!=Some(id.as_str()){return Err(Error::Transport)}
            match reply.get("ok").and_then(Value::as_bool) {
                Some(true)=>{},Some(false)=>return Err(Error::ProviderFailed),None=>return Err(Error::Transport),
            }
            let output=parse(reply)?;
            self.active(c)?;
            Ok(output)
        })();
        if result.is_err()||self.stopped.load(Ordering::Acquire){state.pipes.take();}
        result
    }
}
fn sized_text(s:&str,max:usize)->bool{!s.trim().is_empty()&&!s.contains('\0')&&s.chars().count()<=max}
