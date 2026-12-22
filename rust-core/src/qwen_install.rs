//! Resolve optional Qwen packages from trusted lockfiles. This does not download,
//! execute an installer, or read paths outside the application-owned provider root.
use crate::qwen_provider::{Device, Kind, Profile, WorkerConfig};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{self, File},
    io::Read,
    path::{Component, Path},
    sync::atomic::{AtomicBool, Ordering},
};

const MODELS: &str = include_str!("../../models/qwen-speech-manifest.preview.json");
const MAX_LOCK: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const MAX_BYTES: u64 = 24 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageError { NotProvisioned, UntrustedLock, Damaged, Cancelled }
impl std::fmt::Display for PackageError {
    fn fmt(&self,out:&mut std::fmt::Formatter<'_>)->std::fmt::Result {
        out.write_str(match self {
            Self::NotProvisioned=>"This optional Qwen provider has no verified managed runtime installed.",
            Self::UntrustedLock=>"The Qwen provider package is not trusted by this Soulbot build.",
            Self::Damaged=>"The Qwen provider package is incomplete or damaged.",
            Self::Cancelled=>"Qwen package verification cancelled.",
        })
    }
}
impl std::error::Error for PackageError {}

#[derive(Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
struct Asset { path:String, bytes:u64, sha256:String }
#[derive(Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
struct RuntimeLock {
    schema_version:u32, target:String, provider:String, device:String,
    python:String, script:String, files:Vec<Asset>,
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct ModelLock { schema_version:u32, models:Vec<ModelPin> }
#[derive(Deserialize)]
struct ModelPin { repository:String, revision:String, files:Vec<ModelAsset> }
#[derive(Deserialize)]
struct ModelAsset { path:String, bytes:u64, sha256:String }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection { pub kind:Kind, pub profile:Profile, pub device:Device }
impl Selection {
    fn provider(self)->&'static str {match self.kind{Kind::Asr=>"qwen-asr",Kind::Tts=>"qwen-tts"}}
    fn device(self)->&'static str {match self.device{Device::Cpu=>"cpu",Device::Cuda=>"cuda"}}
    fn model(self)->&'static str {match (self.kind,self.profile){
        (Kind::Asr,Profile::Quality)=>"Qwen/Qwen3-ASR-1.7B",
        (Kind::Asr,Profile::Compact)=>"Qwen/Qwen3-ASR-0.6B",
        (Kind::Tts,Profile::Quality)=>"Qwen/Qwen3-TTS-12Hz-1.7B-CustomVoice",
        (Kind::Tts,Profile::Compact)=>"Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice",
    }}
    fn model_dir(self)->&'static str {match self.profile{Profile::Quality=>"quality",Profile::Compact=>"compact"}}
}

fn digest_hex(bytes:&[u8])->String {
    let mut out=String::with_capacity(bytes.len()*2);
    for b in bytes {use std::fmt::Write;write!(out,"{b:02x}").expect("in-memory hex")}
    out
}
fn cancelled(c:&AtomicBool)->Result<(),PackageError>{
    if c.load(Ordering::Acquire){Err(PackageError::Cancelled)}else{Ok(())}
}
fn hex(v:&str,count:usize)->bool{v.len()==count&&v.bytes().all(|b|b.is_ascii_hexdigit())}
fn relative(v:&str)->bool{
    if v.is_empty()||v.len()>512||v.contains('\\')||v.contains(':'){return false}
    let parts=v.split('/').collect::<Vec<_>>();
    parts.len()<=16 && parts.iter().all(|part|{
        if part.is_empty()||part.starts_with('.')||part.ends_with('.')||part.len()>128
            ||!part.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.+".contains(&b)){return false}
        let stem=part.split('.').next().unwrap_or("").to_ascii_uppercase();
        !matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|
            "LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
    })
}
fn safe_meta(p:&Path)->Result<fs::Metadata,PackageError>{
    let meta=fs::symlink_metadata(p).map_err(|_|PackageError::NotProvisioned)?;
    if meta.file_type().is_symlink(){return Err(PackageError::Damaged)}
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()&0x400!=0{return Err(PackageError::Damaged)}
    }
    Ok(meta)
}
fn safe_dir(p:&Path)->Result<(),PackageError>{
    if !p.is_absolute()||p.components().any(|c|matches!(c,Component::ParentDir|Component::CurDir)){return Err(PackageError::Damaged)}
    #[cfg(windows)]
    if !matches!(p.components().next(),Some(Component::Prefix(pre)) if
        matches!(pre.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_))){return Err(PackageError::Damaged)}
    for a in p.ancestors().filter(|x|x.file_name().is_some()){
        if !safe_meta(a)?.is_dir(){return Err(PackageError::Damaged)}
    }
    if !safe_meta(p)?.is_dir(){return Err(PackageError::Damaged)}
    Ok(())
}
fn verify_file(root:&Path,asset:&Asset,c:&AtomicBool)->Result<(),PackageError>{
    cancelled(c)?;
    let target=root.join(&asset.path);
    let parent=target.parent().ok_or(PackageError::Damaged)?;
    safe_dir(parent)?;
    let meta=safe_meta(&target)?;
    if !meta.is_file()||meta.len()!=asset.bytes{return Err(PackageError::Damaged)}
    let mut f=File::open(&target).map_err(|_|PackageError::Damaged)?.take(asset.bytes+1);
    let mut length=0;
    let mut digest=Sha256::new();
    let mut buf=[0;64*1024];
    loop{
        cancelled(c)?;
        let n=f.read(&mut buf).map_err(|_|PackageError::Damaged)?;
        if n==0{break}
        digest.update(&buf[..n]);length+=n as u64;
    }
    if length!=asset.bytes||!digest_hex(&digest.finalize()).eq_ignore_ascii_case(&asset.sha256){return Err(PackageError::Damaged)}
    Ok(())
}
fn verify_tree(root:&Path,assets:&[Asset],locks:&[&str],c:&AtomicBool)->Result<(),PackageError>{
    safe_dir(root)?;
    if assets.is_empty()||assets.len()>MAX_FILES{return Err(PackageError::UntrustedLock)}
    let mut names=BTreeSet::new();
    let mut total=0;
    for file in assets{
        total=file.bytes.checked_add(total).ok_or(PackageError::UntrustedLock)?;
        if !relative(&file.path)||!hex(&file.sha256,64)||total>MAX_BYTES
            ||!names.insert(file.path.to_ascii_lowercase()){return Err(PackageError::UntrustedLock)}
    }
    for file in assets{verify_file(root,file,c)?}
    let mut dirs=VecDeque::from([(root.to_owned(), 0)]);
    let mut actual=BTreeSet::new();
    let mut visited=0;
    while let Some((path,depth))=dirs.pop_front(){
        cancelled(c)?;
        if depth>=16{return Err(PackageError::Damaged)}
        for row in fs::read_dir(path).map_err(|_|PackageError::Damaged)?{
            let row=row.map_err(|_|PackageError::Damaged)?;
            let path=row.path();
            visited+=1;
            if visited>MAX_FILES*2{return Err(PackageError::Damaged)}
            let meta=safe_meta(&path)?;
            if meta.is_dir(){dirs.push_back((path,depth+1));continue}
            let rel=path.strip_prefix(root).map_err(|_|PackageError::Damaged)?
                .to_str().ok_or(PackageError::Damaged)?.replace('\\',"/").to_ascii_lowercase();
            if !meta.is_file()||!actual.insert(rel.clone())||
                (!names.contains(&rel)&&!locks.contains(&rel.as_str())){
                return Err(PackageError::Damaged);
            }
        }
    }
    Ok(())
}

fn load_lock(dir:&Path,pin:&str)->Result<RuntimeLock,PackageError>{
    safe_dir(dir)?;
    let lock_path=dir.join("runtime-manifest.json");
    let meta=safe_meta(&lock_path)?;
    if !meta.is_file()||meta.len() as usize>MAX_LOCK{return Err(PackageError::UntrustedLock)}
    let mut bytes=Vec::new();
    File::open(lock_path).map_err(|_|PackageError::Damaged)?
        .take(MAX_LOCK as u64+1).read_to_end(&mut bytes).map_err(|_|PackageError::Damaged)?;
    if bytes.len()>MAX_LOCK||!digest_hex(&Sha256::digest(&bytes)).eq_ignore_ascii_case(pin){
        return Err(PackageError::UntrustedLock);
    }
    serde_json::from_slice(&bytes).map_err(|_|PackageError::UntrustedLock)
}

/// Full re-verification to run off the UI thread. The runtime pin is supplied by
/// the trusted app build, not from user settings, the runtime itself, or a URL.
/// Missing approved runtime pins leave Qwen unavailable, while Piper/Whisper
/// need not change. This only creates an in-memory config, never starts Qwen.
pub fn verify_installed(root:&Path,selection:Selection,runtime_pin:Option<&str>,
    cancel:&AtomicBool)->Result<WorkerConfig,PackageError>
{
    verify_with_models(root,selection,runtime_pin,MODELS,cancel)
}
fn verify_with_models(root:&Path,s:Selection,pin:Option<&str>,models:&str,c:&AtomicBool)
    ->Result<WorkerConfig,PackageError>
{
    cancelled(c)?;
    let pinned=pin.filter(|v|hex(v,64)).ok_or(PackageError::NotProvisioned)?;
    safe_dir(root)?;
    let provider=root.join(s.provider());
    let runtime=provider.join("runtime").join(s.device());
    let lock=load_lock(&runtime,pinned)?;
    if lock.schema_version!=1||lock.target!="x86_64-pc-windows-msvc"||lock.provider!=s.provider()
        ||lock.device!=s.device()||!relative(&lock.python)||!relative(&lock.script)
        ||lock.python.rsplit('/').next()!=Some("python.exe")
        ||lock.script.rsplit('/').next()!=Some("qwen_speech_worker.py")
        ||!lock.files.iter().any(|a|a.path==lock.python)||!lock.files.iter().any(|a|a.path==lock.script)
    {return Err(PackageError::UntrustedLock);}
    verify_tree(&runtime,&lock.files,&["runtime-manifest.json"],c)?;
    let doc:ModelLock=serde_json::from_str(models).map_err(|_|PackageError::UntrustedLock)?;
    if doc.schema_version!=1{return Err(PackageError::UntrustedLock)}
    let mut pins=doc.models.into_iter().filter(|m|m.repository==s.model());
    let model=pins.next().ok_or(PackageError::UntrustedLock)?;
    if !hex(&model.revision,40)||pins.next().is_some()
        ||!model.files.iter().any(|a|a.path=="model.safetensors")
        ||!model.files.iter().any(|a|a.path=="config.json")
        ||!model.files.iter().all(|a|a.path.ends_with(".json")||a.path.ends_with(".safetensors")
            ||a.path.ends_with(".txt")||a.path=="README.md"||a.path=="LICENSE")
    {return Err(PackageError::UntrustedLock)}
    let data=provider.join("models").join(s.model_dir()).join(&model.revision);
    let assets=model.files.into_iter().map(|x|Asset{path:x.path,bytes:x.bytes,sha256:x.sha256}).collect::<Vec<_>>();
    verify_tree(&data,&assets,&[],c)?;
    let cache=provider.join("cache").join(s.model_dir());
    safe_dir(&cache)?;
    Ok(WorkerConfig{kind:s.kind,profile:s.profile,device:s.device,python:runtime.join(lock.python),
        script:runtime.join(lock.script),model:data,cache})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asset(path:&str,bytes:&[u8])->serde_json::Value {
        json!({"path":path,"bytes":bytes.len(),"sha256":digest_hex(&Sha256::digest(bytes))})
    }
    fn fixture()->(tempfile::TempDir,Selection,String,String){
        let dir=tempfile::tempdir().unwrap();
        let s=Selection{kind:Kind::Tts,profile:Profile::Quality,device:Device::Cpu};
        let rev="0123456789012345678901234567890123456789";
        let base=dir.path().join(s.provider());
        let runtime=base.join("runtime/cpu");
        let model=base.join("models/quality").join(rev);
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&model).unwrap();
        fs::create_dir_all(base.join("cache/quality")).unwrap();
        fs::write(runtime.join("python.exe"),b"fixture-not-executable").unwrap();
        fs::write(runtime.join("qwen_speech_worker.py"),b"fixture-script").unwrap();
        fs::write(model.join("config.json"),b"{}").unwrap();
        fs::write(model.join("model.safetensors"),b"fixture-weight").unwrap();
        let lock=json!({"schemaVersion":1,"target":"x86_64-pc-windows-msvc",
            "provider":s.provider(),"device":"cpu","python":"python.exe","script":"qwen_speech_worker.py",
            "files":[asset("python.exe",b"fixture-not-executable"),asset("qwen_speech_worker.py",b"fixture-script")]});
        let bytes=serde_json::to_vec(&lock).unwrap();
        let pin=digest_hex(&Sha256::digest(&bytes));
        fs::write(runtime.join("runtime-manifest.json"),bytes).unwrap();
        let models=json!({"schemaVersion":1,"models":[{
            "repository":s.model(),"revision":rev,
            "files":[asset("config.json",b"{}"),asset("model.safetensors",b"fixture-weight")]}]});
        (dir,s,pin,models.to_string())
    }
    #[test]
    fn windows_runtime_paths_allow_wheel_plus_without_unsafe_components(){
        for good in ["torch-2.11.0+cpu.dist-info/METADATA", "torch/include/c10/util/C++17.h"] {
            assert!(relative(good), "{good}");
        }
        for bad in ["../x", "x/CON+suffix/../y", "NUL.+x", "C:/x", "x/y:ads",
            "x\\y", "x/\0y", "x./y", "/x", "x//y"] {
            assert!(!relative(bad), "{bad:?}");
        }
    }
    #[test]
    fn missing_trust_pin_does_not_accept_local_self_signed_lock(){
        let (d,s,_,m)=fixture();
        let c=AtomicBool::new(false);
        assert!(matches!(verify_installed(d.path(),s,None,&c),Err(PackageError::NotProvisioned)));
        assert!(matches!(verify_with_models(d.path(),s,None,&m,&c),Err(PackageError::NotProvisioned)));
        assert!(matches!(verify_with_models(d.path(),s,Some(&"0".repeat(64)),&m,&c),Err(PackageError::UntrustedLock)));
    }
    #[test]
    fn accepts_exact_runtime_and_model_and_detects_damage_without_launching(){
        let (d,s,p,m)=fixture();
        let c=AtomicBool::new(false);
        let installed=verify_with_models(d.path(),s,Some(&p),&m,&c).unwrap();
        assert_eq!(installed.kind,Kind::Tts);
        assert_eq!(installed.python.file_name().unwrap(),"python.exe");
        fs::write(installed.model.join("model.safetensors"),b"fixture-weighu").unwrap();
        assert!(matches!(verify_with_models(d.path(),s,Some(&p),&m,&c),Err(PackageError::Damaged)));
    }
    #[test]
    fn rejects_unlisted_python_or_cancelled_verification(){
        let (d,s,p,m)=fixture();
        let c=AtomicBool::new(false);
        fs::write(d.path().join("qwen-tts/runtime/cpu/sitecustomize.py"),b"fixture").unwrap();
        assert!(matches!(verify_with_models(d.path(),s,Some(&p),&m,&c),Err(PackageError::Damaged)));
        c.store(true,Ordering::Release);
        assert!(matches!(verify_with_models(d.path(),s,Some(&p),&m,&c),Err(PackageError::Cancelled)));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_linked_runtime_dependency(){
        let (d,s,p,m)=fixture();
        let c=AtomicBool::new(false);
        let bin=d.path().join("qwen-tts/runtime/cpu/python.exe");
        let other=d.path().join("other-exe");
        fs::write(&other,b"fixture-not-executable").unwrap();
        fs::remove_file(&bin).unwrap();
        std::os::unix::fs::symlink(other,bin).unwrap();
        assert!(matches!(verify_with_models(d.path(),s,Some(&p),&m,&c),Err(PackageError::Damaged)));
    }
}
