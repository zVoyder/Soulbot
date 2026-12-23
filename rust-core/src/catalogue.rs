//! Pinned model data only. Call install and resolve on a worker; they can read large files.
use reqwest::{Client, Url, header::ACCEPT_ENCODING, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, RecvTimeoutError},
};
use std::thread;
use std::time::{Duration, Instant};

const BUNDLED: &str = include_str!("../../models/catalog.json");
const CHUNK: usize = 64 * 1024;
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024 * 1024;
const MAX_PACKAGE_BYTES: u64 = 40 * 1024 * 1024 * 1024;
const NETWORK_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8 * 60 * 60);
const CANCEL_POLL: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub enum CatalogueError {
    InvalidCatalogue(&'static str),
    UnknownModel,
    NotInstalled,
    DamagedInstall(String),
    InvalidRoot,
    Cancelled,
    Io { stage: &'static str, source: io::Error },
    Transport(&'static str),
    HttpStatus(u16),
    SizeMismatch(String),
    DigestMismatch(String),
}
impl fmt::Display for CatalogueError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCatalogue(detail) => write!(out, "Invalid bundled model catalogue: {detail}."),
            Self::UnknownModel => out.write_str("That model is not in the bundled catalogue."),
            Self::NotInstalled => out.write_str("That model is not installed."),
            Self::DamagedInstall(asset) => write!(out, "Installed model has invalid or missing data: {asset}."),
            Self::InvalidRoot => out.write_str("The model directory must be an absolute local directory."),
            Self::Cancelled => out.write_str("Model download cancelled."),
            Self::Io { stage, source } => write!(out, "{stage}: {source}"),
            Self::Transport(message) => out.write_str(message),
            Self::HttpStatus(code) => write!(out, "The model host returned HTTP {code}."),
            Self::SizeMismatch(asset) => write!(out, "Model file size does not match the catalogue: {asset}."),
            Self::DigestMismatch(asset) => write!(out, "Model file checksum does not match the catalogue: {asset}."),
        }
    }
}
impl std::error::Error for CatalogueError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if let Self::Io { source, .. } = self { Some(source) } else { None }
    }
}
fn io_at(stage: &'static str, source: io::Error) -> CatalogueError {
    CatalogueError::Io { stage, source }
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), CatalogueError> {
    if cancel.load(Ordering::Acquire) { Err(CatalogueError::Cancelled) } else { Ok(()) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all="lowercase")]
pub enum ModelKind { Llm, Stt, Tts }
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModelFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all="camelCase")]
pub struct ModelPackage {
    pub id: String,
    pub kind: ModelKind,
    pub engine: String,
    pub title: String,
    pub source: String,
    pub revision: String,
    pub license: String,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub routing_preset: Option<String>,
    pub files: Vec<ModelFile>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}
impl ModelPackage {
    pub fn total_bytes(&self) -> u64 { self.files.iter().fold(0u64,|sum,file|sum.saturating_add(file.bytes)) }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all="camelCase")]
pub enum InstallStatus { NotInstalled, Installed, Damaged }
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all="camelCase")]
pub struct InstallProgress {
    pub id: String,
    pub current_file: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all="camelCase")]
pub struct InstalledModel {
    pub id:String,
    pub revision:String,
    pub directory:PathBuf,
    pub primary_model:PathBuf,
    pub config_file:Option<PathBuf>,
    pub files:BTreeMap<String,PathBuf>,
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Document { schema_version:u32, packages:Vec<ModelPackage> }

fn hex(s:&str,n:usize)->bool { s.len()==n && s.bytes().all(|b|b.is_ascii_hexdigit()) }
fn clean_id(s: &str) -> bool {
    !s.is_empty() && s.len()<=96 && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase()||b.is_ascii_digit())
        && s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"-_.".contains(&b)) && !s.ends_with('.')
}
fn path_segment(s:&str)->bool {
    if s.is_empty()||s.len()>128||s.starts_with('.')||s.ends_with('.')||
        !s.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.".contains(&b)){return false;}
    let head=s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    !matches!(head.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|
        "LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9")
}
fn allowed_asset(name:&str,kind:ModelKind)->bool {
    if name=="MODEL_CARD" || name=="LICENSE" || name=="README.md" || name.ends_with(".txt") {return true;}
    match kind {
        ModelKind::Llm=>name.ends_with(".gguf"),
        ModelKind::Stt=>name.ends_with(".bin"),
        ModelKind::Tts=>name.ends_with(".onnx")||name.ends_with(".onnx.json"),
    }
}
fn model_layout(package:&ModelPackage)->Result<(&str,Option<String>),CatalogueError>{
    if package.kind==ModelKind::Tts&&package.engine=="Pocket TTS"{
        let required=["languages/italian/model.safetensors","languages/italian/tokenizer.json","languages/italian/embeddings/giovanni.safetensors","README.md"];
        if package.id!="pocket-tts-it-giovanni"||package.files.len()!=required.len()||!required.iter().all(|p|package.files.iter().any(|f|f.path==*p)){
            return Err(CatalogueError::InvalidCatalogue("invalid Pocket TTS model package"));
        }
        let model=package.files.iter().find(|f|f.path==required[0]).unwrap();
        return Ok((&model.path,Some(required[1].into())))
    }
    if package.kind==ModelKind::Tts&&package.engine=="Linnet"{
        let required=["linnet-en-35m.fp16.safetensors","tokenizer.model","voices/linnet-en-f1.npy","voices/linnet-en-m1.npy","LICENSE","NOTICE"];
        if package.id!="linnet-en-35m"||package.files.len()!=required.len()||!required.iter().all(|p|package.files.iter().any(|f|f.path==*p)){
            return Err(CatalogueError::InvalidCatalogue("invalid Linnet model package"));
        }
        let model=package.files.iter().find(|f|f.path==required[0]).unwrap();
        return Ok((&model.path,Some(required[1].into())))
    }
    if package.kind==ModelKind::Tts&&package.engine=="qwentts.cpp"{
        let mut talkers=package.files.iter().filter(|f|f.path.starts_with("qwen-talker-")&&f.path.ends_with(".gguf"));
        let mut codecs=package.files.iter().filter(|f|f.path.starts_with("qwen-tokenizer-")&&f.path.ends_with(".gguf"));
        let talker=talkers.next().ok_or(CatalogueError::InvalidCatalogue("missing native speech talker"))?;
        let codec=codecs.next().ok_or(CatalogueError::InvalidCatalogue("missing native speech tokenizer"))?;
        if talkers.next().is_some()||codecs.next().is_some()||package.files.iter().filter(|f|f.path.ends_with(".gguf")).count()!=2{
            return Err(CatalogueError::InvalidCatalogue("invalid native speech pair"))
        }
        return Ok((&talker.path,Some(codec.path.clone())))
    }

    if package.kind==ModelKind::Tts&&package.engine=="llama.cpp"{
        let prefix="Qwen3-TTS-12Hz-1.7B-Base-";
        let mut decoders=package.files.iter().filter(|f|f.path.starts_with(prefix)&&f.path.ends_with(".gguf"));
        let mut projectors=package.files.iter().filter(|f|f.path.starts_with("mmproj-Qwen3-TTS-12Hz-1.7B-Base-")&&f.path.ends_with(".gguf"));
        let decoder=decoders.next().ok_or(CatalogueError::InvalidCatalogue("missing clone model"))?;
        let projector=projectors.next().ok_or(CatalogueError::InvalidCatalogue("missing clone codec"))?;
        if decoders.next().is_some()||projectors.next().is_some()||package.files.iter().filter(|f|f.path.ends_with(".gguf")).count()!=2{
            return Err(CatalogueError::InvalidCatalogue("invalid clone GGUF pair"))
        }
        return Ok((&decoder.path,Some(projector.path.clone())))
    }
    if package.kind==ModelKind::Stt&&package.engine=="llama.cpp"{
        let is_gguf=|f:&&ModelFile|f.path.ends_with(".gguf");
        let mut decoders=package.files.iter().filter(|f|f.path.starts_with("Qwen3-ASR-")&&f.path.ends_with(".gguf"));
        let mut projectors=package.files.iter().filter(|f|f.path.starts_with("mmproj-Qwen3-ASR-")&&f.path.ends_with(".gguf"));
        let decoder=decoders.next().ok_or(CatalogueError::InvalidCatalogue("missing ASR decoder"))?;
        let projector=projectors.next().ok_or(CatalogueError::InvalidCatalogue("missing ASR projector"))?;
        if decoders.next().is_some()||projectors.next().is_some()||
            package.files.iter().filter(is_gguf).count()!=2||
            projector.path.strip_prefix("mmproj-")!=Some(decoder.path.as_str()){
            return Err(CatalogueError::InvalidCatalogue("invalid or mismatched ASR GGUF pair"))
        }
        return Ok((&decoder.path,Some(projector.path.clone())))
    }

    let suffix=match package.kind {ModelKind::Llm=>".gguf",ModelKind::Stt=>".bin",ModelKind::Tts=>".onnx"};
    let mut primaries=package.files.iter().filter(|f|f.path.ends_with(suffix));
    let main=primaries.next().ok_or(CatalogueError::InvalidCatalogue("missing primary model"))?.path.as_str();
    if primaries.next().is_some(){ return Err(CatalogueError::InvalidCatalogue("multiple primary models")); }
    if package.kind==ModelKind::Tts {
        let config=format!("{main}.json");
        if !package.files.iter().any(|f|f.path==config){return Err(CatalogueError::InvalidCatalogue("missing voice configuration"));}
        Ok((main,Some(config)))
    }else{Ok((main,None))}
}
fn validate_package(package:&ModelPackage)->Result<(),CatalogueError>{
    let engine=match package.kind{ModelKind::Llm=>"llama.cpp",ModelKind::Stt if package.engine=="llama.cpp"=>"llama.cpp",ModelKind::Stt=>"whisper.cpp",ModelKind::Tts if package.engine=="llama.cpp"=>"llama.cpp",ModelKind::Tts if package.engine=="qwentts.cpp"=>"qwentts.cpp",ModelKind::Tts if package.engine=="Linnet"=>"Linnet",ModelKind::Tts if package.engine=="Pocket TTS"=>"Pocket TTS",ModelKind::Tts=>"Piper"};
    let source=package.source.split('/').collect::<Vec<_>>();
    if !clean_id(&package.id)||!path_segment(&package.id)||package.title.trim().is_empty()||package.engine!=engine||
        package.license.trim().is_empty()||source.len()!=2||!source.iter().all(|s|path_segment(s))||
        !hex(&package.revision,40)||package.files.is_empty()||package.files.len()>32||package.total_bytes()>MAX_PACKAGE_BYTES {
        return Err(CatalogueError::InvalidCatalogue("invalid package metadata"));
    }
    let mut paths=BTreeSet::<String>::new();
    for file in &package.files {
        let segments:Vec<_>=file.path.split('/').collect();
        if file.path.len()>512||segments.len()>9||!segments.iter().all(|s|path_segment(s))||
            !segments.last().is_some_and(|name|allowed_asset(name,package.kind)||(engine=="Pocket TTS"&&matches!(*name,"model.safetensors"|"tokenizer.json"|"giovanni.safetensors"))||(engine=="Linnet"&&matches!(*name,"linnet-en-35m.fp16.safetensors"|"tokenizer.model"|"linnet-en-f1.npy"|"linnet-en-m1.npy"|"NOTICE"))||((package.kind==ModelKind::Tts&&matches!(engine,"qwentts.cpp"|"llama.cpp")||package.kind==ModelKind::Stt&&engine=="llama.cpp")&&name.ends_with(".gguf")))||
            file.bytes==0||file.bytes>MAX_FILE_BYTES||!hex(&file.sha256,64) {
            return Err(CatalogueError::InvalidCatalogue("invalid or unsafe model file"));
        }
        let key=file.path.to_ascii_lowercase();
        if paths.iter().any(|p|p==&key||p.starts_with(&format!("{key}/"))||key.starts_with(&format!("{p}/"))){
            return Err(CatalogueError::InvalidCatalogue("colliding model files"));
        }
        paths.insert(key);
    }
    model_layout(package)?;
    Ok(())
}
fn local_absolute(path:&Path)->bool{
    if !path.is_absolute(){return false;}
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(),Some(Component::Prefix(prefix))
          if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {true}
}
fn metadata(path:&Path)->Result<Option<fs::Metadata>,CatalogueError>{
    match fs::symlink_metadata(path){
        Ok(m)=>Ok(Some(m)),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
        Err(e)=>Err(io_at("Could not check the model library",e)),
    }
}
fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink(){return true;}
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Deny all reparse points (including directory junctions) below the managed root.
        meta.file_attributes()&0x400!=0
    }
    #[cfg(not(windows))]
    {false}
}
fn canonical_root(path:&Path,create:bool)->Result<Option<PathBuf>,CatalogueError>{
    if !local_absolute(path){return Err(CatalogueError::InvalidRoot);}
    if create {fs::create_dir_all(path).map_err(|e|io_at("Could not create the model library",e))?;}
    let Some(meta)=metadata(path)? else {return Ok(None);};
    if is_link(&meta)||!meta.is_dir(){return Err(CatalogueError::InvalidRoot);}
    let canonical=path.canonicalize().map_err(|e|io_at("Could not open the model library",e))?;
    if !local_absolute(&canonical){return Err(CatalogueError::InvalidRoot);}
    Ok(Some(canonical))
}
fn installed_directory(root:&Path,package:&ModelPackage)->PathBuf{
    root.join(format!("{}--{}",package.id,package.revision))
}
fn managed_file(directory:&Path, asset:&ModelFile)->Result<PathBuf,CatalogueError>{
    let damaged=||CatalogueError::DamagedInstall(asset.path.clone());
    if !metadata(directory)?.is_some_and(|m|m.is_dir()&&!is_link(&m)){return Err(damaged());}
    let mut resolved=directory.to_path_buf();
    let mut segments=asset.path.split('/').peekable();
    while let Some(component)=segments.next(){
        resolved.push(component);
        let meta=metadata(&resolved)?.ok_or_else(damaged)?;
        if is_link(&meta){return Err(damaged());}
        if segments.peek().is_some(){
            if !meta.is_dir(){return Err(damaged());}
        }else if !meta.is_file()||meta.len()!=asset.bytes{
            return Err(damaged());
        }
    }
    Ok(resolved)
}
fn installed_result(directory:PathBuf,package:&ModelPackage,files:BTreeMap<String,PathBuf>)->Result<InstalledModel,CatalogueError>{
    let (main,config)=model_layout(package)?;
    let primary_model=files.get(main).ok_or(CatalogueError::InvalidCatalogue("missing primary model path"))?.clone();
    let config_file=config.and_then(|path|files.get(&path).cloned());
    Ok(InstalledModel{id:package.id.clone(),revision:package.revision.clone(),directory,primary_model,config_file,files})
}
pub(crate) fn create_file(path:&Path)->io::Result<File>{
    let mut options=OpenOptions::new();options.create_new(true).write(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
    options.open(path)
}
fn hex_digest(digest:&[u8])->String {
    const HEX:&[u8;16]=b"0123456789abcdef";
    let mut out=String::with_capacity(digest.len()*2);
    for &byte in digest {out.push(char::from(HEX[usize::from(byte>>4)]));out.push(char::from(HEX[usize::from(byte&15)]));}
    out
}
struct Stage(Option<PathBuf>);
impl Stage {
    fn start(root:&Path)->Result<Self,CatalogueError>{
        let mut entropy=[0u8;16];
        getrandom::fill(&mut entropy).map_err(|_|CatalogueError::Transport("Could not allocate a model staging directory."))?;
        let path=root.join(format!(".soulbot-{}-partial",hex_digest(&entropy)));
        let mut builder=fs::DirBuilder::new();
        #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
        builder.create(&path).map_err(|e|io_at("Could not stage the model download",e))?;
        Ok(Self(Some(path)))
    }
}
impl Drop for Stage {
    fn drop(&mut self){if let Some(path)=self.0.take(){let _=fs::remove_dir_all(path);}}
}
pub(crate) fn transfer_bytes(
    mut source:impl Read,
    mut target:impl Write,
    asset:&ModelFile,
    cancel:&AtomicBool,
    mut written:impl FnMut(u64),
)->Result<(),CatalogueError>{
    let mut bytes=0u64;
    let mut digest=Sha256::new();
    let mut buffer=vec![0u8;CHUNK];
    loop{
        check_cancel(cancel)?;
        // Read one trailing byte at most, so a lying/missing Content-Length never writes past the pin.
        let limit=(asset.bytes-bytes+1).min(buffer.len() as u64) as usize;
        let got=source.read(&mut buffer[..limit]);
        check_cancel(cancel)?;
        let n=got.map_err(|e|io_at("Could not read the pinned model data",e))?;
        if n==0{break;}
        bytes+=n as u64;
        if bytes>asset.bytes{return Err(CatalogueError::SizeMismatch(asset.path.clone()));}
        let data=&buffer[..n];
        target.write_all(data).map_err(|e|io_at("Could not write model data",e))?;
        digest.update(data);
        written(bytes);
    }
    if bytes!=asset.bytes{return Err(CatalogueError::SizeMismatch(asset.path.clone()));}
    if !hex_digest(&digest.finalize()).eq_ignore_ascii_case(&asset.sha256){return Err(CatalogueError::DigestMismatch(asset.path.clone()));}
    Ok(())
}

pub struct ModelCatalogue { packages:Vec<ModelPackage> }
impl ModelCatalogue {
    pub fn bundled()->Result<Self,CatalogueError>{Self::parse(BUNDLED)}
    fn parse(raw:&str)->Result<Self,CatalogueError>{
        let file:Document=serde_json::from_str(raw).map_err(|_|CatalogueError::InvalidCatalogue("malformed JSON"))?;
        if file.schema_version!=1||file.packages.is_empty()||file.packages.len()>128{return Err(CatalogueError::InvalidCatalogue("bad version or package count"));}
        let mut ids=BTreeSet::new();
        for package in &file.packages{
            validate_package(package)?;
            if !ids.insert(&package.id){return Err(CatalogueError::InvalidCatalogue("duplicate model ID"));}
        }
        Ok(Self{packages:file.packages})
    }
    pub fn packages(&self)->&[ModelPackage]{&self.packages}
    pub fn package(&self,id:&str)->Option<&ModelPackage>{self.packages.iter().find(|p|p.id==id)}
    fn known(&self,id:&str)->Result<&ModelPackage,CatalogueError>{self.package(id).ok_or(CatalogueError::UnknownModel)}
    /// Fast structural status. Resolve separately before a runtime opens model files.
    pub fn status(&self,root:&Path,id:&str)->Result<InstallStatus,CatalogueError>{
        let package=self.known(id)?;
        let Some(root)=canonical_root(root,false)? else{return Ok(InstallStatus::NotInstalled);};
        let destination=installed_directory(&root,package);
        if metadata(&destination)?.is_none(){return Ok(InstallStatus::NotInstalled);}
        for file in &package.files{
            match managed_file(&destination,file){
                Ok(_)=>{},
                Err(CatalogueError::DamagedInstall(_))=>return Ok(InstallStatus::Damaged),
                Err(e)=>return Err(e),
            }
        }
        Ok(InstallStatus::Installed)
    }
    pub fn resolve(&self,root:&Path,id:&str)->Result<InstalledModel,CatalogueError>{
        self.resolve_cancellable(root,id,&AtomicBool::new(false))
    }
    pub fn resolve_cancellable(&self,root:&Path,id:&str,cancel:&AtomicBool)->Result<InstalledModel,CatalogueError>{
        check_cancel(cancel)?;
        let package=self.known(id)?;
        let root=canonical_root(root,false)?.ok_or(CatalogueError::NotInstalled)?;
        let destination=installed_directory(&root,package);
        if metadata(&destination)?.is_none(){return Err(CatalogueError::NotInstalled);}
        let mut files=BTreeMap::new();
        for file in &package.files{
            let path=managed_file(&destination,file)?;
            transfer_bytes(File::open(&path).map_err(|e|io_at("Could not verify an installed model file",e))?,io::sink(),file,cancel,|_|{})?;
            files.insert(file.path.clone(),path);
        }
        check_cancel(cancel)?;
        installed_result(destination,package,files)
    }
    pub fn install(
        &self,root:&Path,id:&str,cancel:&AtomicBool,on_progress:impl FnMut(InstallProgress),
    )->Result<InstalledModel,CatalogueError>{
        check_cancel(cancel)?;
        self.known(id)?;
        self.install_with_transport(root,id,cancel,on_progress,&HttpsTransport::new()?)
    }
    /// The transport is a trusted host-side test boundary, not a source of model metadata or user URLs.
    pub fn install_with_transport(
        &self,root:&Path,id:&str,cancel:&AtomicBool,mut on_progress:impl FnMut(InstallProgress),transport:&impl ModelTransport,
    )->Result<InstalledModel,CatalogueError>{
        check_cancel(cancel)?;
        let package=self.known(id)?;
        let root=canonical_root(root,true)?.ok_or(CatalogueError::InvalidRoot)?;
        let destination=installed_directory(&root,package);
        if metadata(&destination)?.is_some(){
            return self.resolve_cancellable(&root,id,cancel);
        }
        let mut stage=Stage::start(&root)?;
        let staged=stage.0.as_ref().expect("created model stage");
        let total=package.total_bytes();
        let mut completed=0u64;
        for asset in &package.files{
            check_cancel(cancel)?;
            let target=staged.join(&asset.path);
            fs::create_dir_all(target.parent().expect("file has a stage parent")).map_err(|e|io_at("Could not stage the model file",e))?;
            let url=format!("https://huggingface.co/{}/resolve/{}/{}",package.source,package.revision,asset.path);
            on_progress(InstallProgress{id:id.to_owned(),current_file:asset.path.clone(),downloaded_bytes:completed,total_bytes:total});
            check_cancel(cancel)?;
            let mut last=Instant::now();
            let mut output=create_file(&target).map_err(|e|io_at("Could not create the staged model file",e))?;
            transfer_bytes(transport.open(&url,asset.bytes,cancel)?,&mut output,asset,cancel,|in_file|{
                if last.elapsed()>=Duration::from_millis(100){
                    on_progress(InstallProgress{id:id.to_owned(),current_file:asset.path.clone(),
                        downloaded_bytes:completed+in_file,total_bytes:total});
                    last=Instant::now();
                }
            })?;
            output.sync_all().map_err(|e|io_at("Could not flush the installed model data",e))?;
            completed+=asset.bytes;
            on_progress(InstallProgress{id:id.to_owned(),current_file:asset.path.clone(),downloaded_bytes:completed,total_bytes:total});
        }
        check_cancel(cancel)?;
        if let Err(e)=fs::rename(staged,&destination){
            if metadata(&destination)?.is_some(){
                // Another installer won the race; never delete or trust its files without verification.
                return self.resolve_cancellable(&root,id,cancel);
            }
            return Err(io_at("Could not atomically install the model package",e));
        }
        stage.0.take();
        // Files were verified during streaming. Avoid hashing several GB a second time on install.
        let files=package.files.iter().map(|asset|(asset.path.clone(),destination.join(&asset.path))).collect();
        installed_result(destination,package,files)
    }
}

pub trait ModelTransport {
    fn open<'a>(&'a self,url:&str,bytes:u64,cancel:&'a AtomicBool)->Result<Box<dyn Read+'a>,CatalogueError>;
}
impl<F> ModelTransport for F
where F: Fn(&str,u64)->Result<Box<dyn Read>,CatalogueError>,
{
    fn open<'a>(&'a self,url:&str,bytes:u64,_cancel:&'a AtomicBool)->Result<Box<dyn Read+'a>,CatalogueError>{self(url,bytes)}
}
pub(crate) struct HttpsTransport(Client);
fn allowed_host(url:&Url)->bool{
    url.scheme()=="https"&&url.port().is_none_or(|p|p==443)&&url.username().is_empty()&&url.password().is_none()&&
    matches!(url.host_str(),Some("huggingface.co"|"cdn-lfs.huggingface.co"|"cdn-lfs-us-1.hf.co"|"cdn-lfs-eu-1.hf.co"|
        "cdn-lfs.hf.co"|"cas-bridge.xethub.hf.co"|"cas-bridge.xethub.huggingface.co"|
        "us.aws.cdn.hf.co"))
}
impl HttpsTransport{
    pub(crate) fn new()->Result<Self,CatalogueError>{
        let client=Client::builder().https_only(true).connect_timeout(Duration::from_secs(25)).read_timeout(NETWORK_IDLE_TIMEOUT).timeout(REQUEST_TIMEOUT)
          .redirect(Policy::custom(|redirect|{
              if redirect.previous().len()>=6 || !allowed_host(redirect.url()){redirect.error("non-allowlisted model redirect")}
              else{redirect.follow()}
          })).user_agent("Soulbot model downloader").build().map_err(|_|CatalogueError::Transport("Could not create the model download client."))?;
        Ok(Self(client))
    }
}
type ChunkResult=io::Result<Vec<u8>>;
struct CancellableReader<'a>{
    incoming:Receiver<ChunkResult>, pending:io::Cursor<Vec<u8>>, cancel:&'a AtomicBool,
}
impl Read for CancellableReader<'_>{
    fn read(&mut self,buf:&mut[u8])->io::Result<usize>{
        if buf.is_empty(){return Ok(0);}
        loop{
            if self.cancel.load(Ordering::Acquire){return Err(io::Error::new(io::ErrorKind::Interrupted,"model download cancelled"));}
            let ready=self.pending.read(buf)?;
            if ready!=0{return Ok(ready);}
            match self.incoming.recv_timeout(CANCEL_POLL){
                Ok(result)=>self.pending=io::Cursor::new(result?),
                Err(RecvTimeoutError::Disconnected)=>return Ok(0),
                Err(RecvTimeoutError::Timeout)=>{},
            }
        }
    }
}
impl ModelTransport for HttpsTransport{
    fn open<'a>(&'a self,url:&str,bytes:u64,cancel:&'a AtomicBool)->Result<Box<dyn Read+'a>,CatalogueError>{
        check_cancel(cancel)?;
        let url=Url::parse(url).map_err(|_|CatalogueError::Transport("Invalid pinned model URL."))?;
        if !allowed_host(&url){return Err(CatalogueError::Transport("Unapproved model host."));}
        let client=self.0.clone();
        let (header_write,header_read)=mpsc::sync_channel(1);
        let (send,recv)=mpsc::sync_channel::<ChunkResult>(2);
        thread::Builder::new().name("soulbot-model-https".into()).spawn(move||{
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(_) => {
                    let _ = header_write.send(Err(CatalogueError::Transport("Could not prepare the model download worker.")));
                    return;
                }
            };
            runtime.block_on(async move {
                let response=client.get(url).header(ACCEPT_ENCODING,"identity").send().await.map_err(|error| {
                    let description = if error.is_timeout() { "The connection to the model host timed out." }
                        else if error.is_redirect() { "The model host returned a redirect outside the approved catalogue hosts." }
                        else if error.is_connect() { "Could not connect to the model host over HTTPS." }
                        else { "Could not fetch the pinned model asset over HTTPS." };
                    CatalogueError::Transport(description)
                });
                let mut response=match response{
                    Ok(r) if r.status().as_u16()==200=>r,
                    Ok(r)=>{let _=header_write.send(Err(CatalogueError::HttpStatus(r.status().as_u16())));return;}
                    Err(e)=>{let _=header_write.send(Err(e));return;}
                };
                if response.content_length().is_some_and(|n|n!=bytes){
                    let _=header_write.send(Err(CatalogueError::Transport("Model host returned an unexpected file size.")));
                    return;
                }
                if header_write.send(Ok(())).is_err(){return;}
                let mut sent=0u64;
                while sent<=bytes {
                    match response.chunk().await {
                        Ok(None)=>return,
                        Ok(Some(chunk))=>{
                            for part in chunk.chunks(CHUNK) {
                                let accepted=(bytes-sent+1).min(part.len() as u64) as usize;
                                sent+=accepted as u64;
                                if send.send(Ok(part[..accepted].to_vec())).is_err()||sent>bytes{return;}
                            }
                        },
                        Err(_)=>{
                            let _=send.send(Err(io::Error::other("Model host stopped sending data or the connection timed out.")));
                            return;
                        }
                    }
                }
            });
        }).map_err(|e|io_at("Could not start the model download worker",e))?;
        loop{
            check_cancel(cancel)?;
            match header_read.recv_timeout(CANCEL_POLL){
                Ok(Ok(()))=>return Ok(Box::new(CancellableReader{incoming:recv,pending:io::Cursor::new(Vec::new()),cancel})),
                Ok(Err(e))=>return Err(e),
                Err(RecvTimeoutError::Disconnected)=>return Err(CatalogueError::Transport("Model download worker stopped before receiving headers.")),
                Err(RecvTimeoutError::Timeout)=>{},
            }
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    use std::cell::Cell;
    use std::io::Cursor;
    use std::sync::atomic::AtomicU64;
    static SEQ:AtomicU64=AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new()->Self{
            let path=std::env::temp_dir().join(format!("soulbot-model-test-{}-{}",std::process::id(),SEQ.fetch_add(1,Ordering::Relaxed)));
            fs::create_dir(&path).unwrap();Self(path)
        }
        fn path(&self)->&Path { &self.0 }
        fn empty(&self)->bool { fs::read_dir(self.path()).unwrap().next().is_none() }
    }
    impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    const ID:&str="fixture-voice";
    const REV:&str="0123456789abcdef0123456789abcdef01234567";
    const MODEL:&[u8]=b"fake onnx fixture";
    const CONFIG:&[u8]=b"{}";
    fn manifest(model_path:&str,config_path:&str)->String{
        json!({"schemaVersion":1,"packages":[{
            "id":ID,"kind":"tts","engine":"Piper","title":"Local fixture","source":"owner/repo","revision":REV,
            "license":"CC0-1.0","languages":["it-IT"],"routingPreset":"light","futureMetadata":true,
            "files":[
              {"path":model_path,"bytes":MODEL.len(),"sha256":hex_digest(&Sha256::digest(MODEL))},
              {"path":config_path,"bytes":CONFIG.len(),"sha256":hex_digest(&Sha256::digest(CONFIG))}
            ]
        }]}).to_string()
    }
    fn catalogue()->ModelCatalogue{
        ModelCatalogue::parse(&manifest("nested/voice.onnx","nested/voice.onnx.json")).unwrap()
    }
    fn fixture_transport(url:&str,len:u64)->Result<Box<dyn Read>,CatalogueError>{
        assert!(url.starts_with(&format!("https://huggingface.co/owner/repo/resolve/{REV}/nested/")));
        let supplied=if url.ends_with(".onnx.json"){CONFIG}else{MODEL};
        assert_eq!(len,supplied.len() as u64);
        Ok(Box::new(Cursor::new(supplied)))
    }
    #[test]
    fn bundled_metadata_preserves_package_kinds_language_routing_and_sizes(){
        let c=ModelCatalogue::bundled().unwrap();
        assert!(c.packages().len()>=6);
        let voice=c.package("piper-it-paola-medium").unwrap();
        assert_eq!(voice.kind,ModelKind::Tts);
        assert!(voice.languages.contains(&"it-IT".into()));
        let deep=c.package("qwen35-9b-q4km").unwrap();
        assert_eq!(deep.routing_preset.as_deref(),Some("deep"));
        assert_eq!(deep.total_bytes(),5627044256);
        assert!(catalogue().package(ID).unwrap().extra["futureMetadata"].as_bool().unwrap());
    }
    #[test]
    fn pocket_italian_presets_only_package_is_optional(){
        let c=ModelCatalogue::bundled().unwrap();let root=Fixture::new();
        let package=c.package("pocket-tts-it-giovanni").unwrap();
        assert_eq!(package.engine,"Pocket TTS");assert_eq!(package.languages,vec!["it".to_string()]);
        assert_eq!(package.files.len(),4);assert!(package.source.ends_with("without-voice-cloning"));
        assert!(package.total_bytes()<224_000_000);
        assert_eq!(c.status(root.path(),&package.id).unwrap(),InstallStatus::NotInstalled);
        assert!(root.empty());
    }
    #[test]
    fn linnet_package_is_optional_and_has_two_exact_named_voices(){
        let c=ModelCatalogue::bundled().unwrap();let root=Fixture::new();
        let package=c.package("linnet-en-35m").unwrap();
        assert_eq!(package.engine,"Linnet");
        assert_eq!(package.languages,vec!["en".to_string()]);
        assert_eq!(package.files.len(),6);
        assert!(package.total_bytes()<84_000_000);
        assert_eq!(c.status(root.path(),&package.id).unwrap(),InstallStatus::NotInstalled);
        assert!(root.empty());
    }
    #[test]
    fn optional_piper_voices_stay_download_only_and_language_specific(){
        let c=ModelCatalogue::bundled().unwrap();
        let root=Fixture::new();
        let voices:Vec<_>=c.packages().iter().filter(|p| p.engine=="Piper").collect();
        assert!(voices.len()>=17);
        for p in voices {
            assert!(p.languages.len()==1);
            assert!(p.files.iter().any(|f| f.path.ends_with("/MODEL_CARD")));
            assert_eq!(c.status(root.path(),&p.id).unwrap(),InstallStatus::NotInstalled);
        }
        let serena=c.package("piper-it-serena-medium").unwrap();
        assert_eq!(serena.languages,vec!["it-IT".to_string()]);
        assert!(serena.total_bytes()<70_000_000);
        assert!(root.empty());
    }
    #[test]
    fn added_piper_voice_packages_are_optional_and_integrity_pinned(){
        let c=ModelCatalogue::bundled().unwrap();
        let root=Fixture::new();
        for (id,language,total) in [
            ("piper-it-riccardo-x-low","it-IT",28135212),
            ("piper-en-bryce-medium","en-US",63536750),
            ("piper-en-northern-male-medium","en-GB",63228698),
            ("piper-en-ljspeech-high","en-US",114204494),
        ]{
            let package=c.package(id).unwrap();
            assert_eq!(package.engine,"Piper");
            assert_eq!(package.languages,vec![language.to_string()]);
            assert_eq!(package.total_bytes(),total);
            assert_eq!(package.source,"rhasspy/piper-voices");
            assert_eq!(package.revision,"97f2183611472245675bc257b5849a85ad0e853e");
            assert_eq!(package.files.len(),3);
            assert!(package.files.iter().any(|f| f.path.ends_with("/MODEL_CARD")));
            assert_eq!(c.status(root.path(),id).unwrap(),InstallStatus::NotInstalled);
        }
        assert!(root.empty());
    }
    #[test]
    fn install_is_atomic_and_verified_resolve_detects_same_size_tampering(){
        let c=catalogue();let root=Fixture::new();let running=AtomicBool::new(false);
        assert_eq!(c.status(root.path(),ID).unwrap(),InstallStatus::NotInstalled);
        assert!(matches!(c.resolve(root.path(),ID),Err(CatalogueError::NotInstalled)));
        let mut updates=Vec::new();
        let installed=c.install_with_transport(root.path(),ID,&running,|u|{
            assert_eq!(c.status(root.path(),ID).unwrap(),InstallStatus::NotInstalled);
            updates.push(u);
        },&fixture_transport).unwrap();
        assert_eq!(c.status(root.path(),ID).unwrap(),InstallStatus::Installed);
        assert_eq!(updates.last().unwrap().downloaded_bytes,(MODEL.len()+CONFIG.len()) as u64);
        assert_eq!(updates.last().unwrap().total_bytes,(MODEL.len()+CONFIG.len()) as u64);
        assert_eq!(fs::read(&installed.primary_model).unwrap(),MODEL);
        assert_eq!(fs::read(installed.config_file.as_ref().unwrap()).unwrap(),CONFIG);
        assert_eq!(c.resolve(root.path(),ID).unwrap().primary_model,installed.primary_model);
        let called=Cell::new(false);
        let already=|_:&str,_:u64| -> Result<Box<dyn Read>,CatalogueError>{called.set(true);unreachable!()};
        assert!(c.install_with_transport(root.path(),ID,&running,|_|{},&already).is_ok());
        assert!(!called.get());
        fs::write(&installed.primary_model,vec![b'x';MODEL.len()]).unwrap();
        assert!(matches!(c.resolve(root.path(),ID),Err(CatalogueError::DigestMismatch(_))));
        fs::write(&installed.primary_model,b"short").unwrap();
        assert_eq!(c.status(root.path(),ID).unwrap(),InstallStatus::Damaged);
    }
    #[test]
    fn rejects_bad_digest_and_oversize_and_cleans_failed_stages(){
        let c=catalogue();let root=Fixture::new();let running=AtomicBool::new(false);
        let bad=|_:&str,n:u64| -> Result<Box<dyn Read>,CatalogueError>{Ok(Box::new(Cursor::new(vec![b'x';n as usize])))};
        assert!(matches!(c.install_with_transport(root.path(),ID,&running,|_|{},&bad),Err(CatalogueError::DigestMismatch(_))));
        assert!(root.empty());
        let oversized=|_:&str,n:u64| -> Result<Box<dyn Read>,CatalogueError>{Ok(Box::new(Cursor::new(vec![0;n as usize+16384])))};
        assert!(matches!(c.install_with_transport(root.path(),ID,&running,|_|{},&oversized),Err(CatalogueError::SizeMismatch(_))));
        assert!(root.empty());
    }
    #[test]
    fn cancellation_cleans_stage_and_never_opens_unknown_package(){
        let c=catalogue();let root=Fixture::new();let cancel=AtomicBool::new(false);
        let caller=Cell::new(false);
        let disallowed=|_:&str,_:u64| -> Result<Box<dyn Read>,CatalogueError>{caller.set(true);unreachable!()};
        assert!(matches!(c.install_with_transport(root.path(),"../../runner",&cancel,|_|{},&disallowed),Err(CatalogueError::UnknownModel)));
        assert!(!caller.get());assert!(root.empty());
        let result=c.install_with_transport(root.path(),ID,&cancel,|u|{
            if u.downloaded_bytes>=MODEL.len() as u64{cancel.store(true,Ordering::Release);}
        },&fixture_transport);
        assert!(matches!(result,Err(CatalogueError::Cancelled)));
        assert!(root.empty());
    }
    #[test]
    fn rejects_unsafe_catalogue_paths_and_non_https_redirects(){
        assert!(ModelCatalogue::parse(&manifest("../voice.onnx","../voice.onnx.json")).is_err());
        assert!(ModelCatalogue::parse(&manifest("NUL.onnx","NUL.onnx.json")).is_err());
        assert!(ModelCatalogue::parse(&manifest("file.exe","file.exe.json")).is_err());
        assert!(ModelCatalogue::parse(&manifest("nested/voice.onnx","Nested/VOICE.onnx")).is_err());
        for url in ["http://huggingface.co/abc","https://huggingface.co.evil.example/a","https://huggingface.co:81/a",
            "https://someone@huggingface.co/a","https://127.0.0.1/a"] {
            assert!(!allowed_host(&Url::parse(url).unwrap()),"{url}");
        }
        assert!(allowed_host(&Url::parse("https://cas-bridge.xethub.hf.co/file").unwrap()));
        assert!(allowed_host(&Url::parse("https://us.aws.cdn.hf.co/xet-bridge-us/file").unwrap()));
        assert!(!allowed_host(&Url::parse("https://us.aws.cdn.hf.co.invalid/file").unwrap()));
    }
    #[cfg(unix)]
    #[test]
    fn resolver_does_not_follow_links_inside_an_install(){
        let c=catalogue();let root=Fixture::new();let cancel=AtomicBool::new(false);
        let model=c.install_with_transport(root.path(),ID,&cancel,|_|{},&fixture_transport).unwrap();
        let other=root.path().join("attacker.onnx");fs::write(&other,MODEL).unwrap();
        fs::remove_file(&model.primary_model).unwrap();
        std::os::unix::fs::symlink(other,&model.primary_model).unwrap();
        assert_eq!(c.status(root.path(),ID).unwrap(),InstallStatus::Damaged);
        assert!(matches!(c.resolve(root.path(),ID),Err(CatalogueError::DamagedInstall(_))));
    }
}



#[cfg(test)]
mod native_asr_catalogue_tests {
    use super::*;
    #[test]fn native_asr_uses_exact_matching_decoder_and_projector(){
        let catalogue=ModelCatalogue::bundled().unwrap();
        let package=catalogue.package("qwen3-asr-native-0.6b-q8").unwrap();
        let (decoder,projector)=model_layout(package).unwrap();
        assert_eq!(decoder,"Qwen3-ASR-0.6B-Q8_0.gguf");
        assert_eq!(projector.as_deref(),Some("mmproj-Qwen3-ASR-0.6B-Q8_0.gguf"));
        assert_eq!(package.total_bytes(),1_019_142_080);
        let mut bad=package.clone();
        bad.files[1].path="mmproj-Qwen3-ASR-1.7B-Q8_0.gguf".into();
        assert!(validate_package(&bad).is_err());
    }
}
