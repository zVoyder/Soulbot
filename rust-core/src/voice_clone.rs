//! Owner-consented local voice references. Never imported/exported as a character
//! and never sent to any external service. No biometric identification or access
//! decisions. Only trusted native workspace actions may invoke these methods.
use crate::validate_wave;
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{fs,io::{Read,Write},path::{Path,PathBuf,Component}};

const MAX_VOICES:usize=24;
const MAX_REFERENCE:usize=1_500_000;
pub fn is_clone_id(id:&str)->bool{
    id.strip_prefix("clone-").is_some_and(|s|s.len()==32&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))
}
fn text(s:&str,n:usize)->Result<String,String>{
    let s=s.trim();
    if s.is_empty()||s.len()>n||s.chars().any(char::is_control){return Err("Use nonempty, plain text within the allowed length.".into())}
    Ok(s.into())
}
fn safe(path:&Path, file:bool)->bool{
    if !path.is_absolute()||path.components().any(|c|matches!(c,Component::ParentDir|Component::CurDir)){return false}
    #[cfg(windows)]
    if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_))){return false}
    let Ok(meta)=fs::symlink_metadata(path)else{return false};
    if if file{!meta.is_file()}else{!meta.is_dir()}{return false}
    path.ancestors().filter(|p|p.file_name().is_some()).all(|p|{
        let Ok(m)=fs::symlink_metadata(p)else{return false};
        #[cfg(windows)]
        {use std::os::windows::fs::MetadataExt;if m.file_attributes()&0x400!=0{return false}}
        !m.file_type().is_symlink()
    })
}
pub fn validate_reference(wav:&[u8],transcript:Option<&str>,consent:bool)->Result<Option<String>,String>{
    if !consent{return Err("Confirm you own the voice or have its speaker's permission.".into())}
    let f=validate_wave(wav).map_err(|_|"Choose a valid PCM WAV file.")?;
    if wav.len()>MAX_REFERENCE||f.channels!=1||!matches!(f.sample_rate,16_000|24_000)||
        !(3*f.sample_rate as usize..=30*f.sample_rate as usize).contains(&f.frames){
        return Err("Record 3–30 seconds of mono PCM16 audio at 16 or 24 kHz.".into())
    }
    transcript.filter(|t|!t.trim().is_empty()).map(|t|text(t,1500)).transpose()
}
#[derive(Clone,Serialize)]
pub struct VoiceInfo {pub id:String,pub name:String}
#[derive(Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
struct Metadata {version:u32,id:String,name:String,transcript:Option<String>,size:usize,sha256:String}
pub struct VoiceReference {pub info:VoiceInfo,pub wav:Vec<u8>,pub transcript:Option<String>}
pub struct VoiceStore{root:PathBuf}
impl VoiceStore {
    pub fn new(root:PathBuf)->Self{Self{root}}
    fn root(&self,create:bool)->Result<bool,String>{
        let parent=self.root.parent().ok_or("Voice data directory is unavailable.")?;
        if !safe(parent,false){return Err("Unsafe local voice folder.".into())}
        match fs::symlink_metadata(&self.root){
            Ok(_)=>{},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound&&create=>fs::create_dir(&self.root).map_err(|_|"Cannot create voice folder.")?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(false),
            Err(_)=>return Err("Voice folder is unavailable.".into())
        }
        if !safe(&self.root,false){return Err("Unsafe local voice folder.".into())}
        Ok(true)
    }
    fn directory(&self,id:&str)->Result<PathBuf,String>{
        if !is_clone_id(id)||!self.root(false)?{return Err("Local cloned voice not found.".into())}
        let dir=self.root.join(id);
        if !safe(&dir,false){return Err("Local cloned voice not found.".into())}
        Ok(dir)
    }
    fn metadata(dir:&Path,id:&str)->Result<Metadata,String>{
        let path=dir.join("voice.json");
        if !safe(&path,true){return Err("Local voice data is inaccessible.".into())}
        let mut bytes=Vec::new();
        fs::File::open(path).map_err(|_|"Cannot read local voice metadata.")?.take(8193).read_to_end(&mut bytes).map_err(|_|"Cannot read local voice metadata.")?;
        if bytes.len()>8192{return Err("Local voice metadata is invalid.".into())}
        let m:Metadata=serde_json::from_slice(&bytes).map_err(|_|"Invalid local voice metadata.")?;
        if m.version!=1||m.id!=id||text(&m.name,80).is_err()||m.size>MAX_REFERENCE||
            m.sha256.len()!=64||!m.sha256.bytes().all(|b|b.is_ascii_hexdigit()){
            return Err("Invalid local voice metadata.".into())
        }
        Ok(m)
    }
    pub fn list(&self)->Result<Vec<VoiceInfo>,String>{
        if !self.root(false)?{return Ok(Vec::new())}
        let mut items=Vec::new();
        for row in fs::read_dir(&self.root).map_err(|_|"Cannot read local voices.")?{
            let row=row.map_err(|_|"Cannot read local voices.")?;
            let Some(id)=row.file_name().to_str().map(str::to_owned) else{continue};
            if !is_clone_id(&id){continue}
            let dir=self.directory(&id)?;
            let m=Self::metadata(&dir,&id)?;
            items.push(VoiceInfo{id,name:m.name});
        }
        items.sort_by(|a,b|a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        Ok(items)
    }
    pub fn get(&self,id:&str)->Result<VoiceReference,String>{
        let dir=self.directory(id)?;
        let m=Self::metadata(&dir,id)?;
        let file=dir.join("reference.wav");
        if !safe(&file,true){return Err("Local reference is unavailable.".into())}
        let mut wav=Vec::new();
        fs::File::open(file).map_err(|_|"Cannot read local reference.")?.take(MAX_REFERENCE as u64+1)
            .read_to_end(&mut wav).map_err(|_|"Cannot read local reference.")?;
        if wav.len()!=m.size||format!("{:x}",Sha256::digest(&wav))!=m.sha256{return Err("Local reference no longer matches the saved voice.".into())}
        let transcript=validate_reference(&wav,m.transcript.as_deref(),true)?;
        Ok(VoiceReference{info:VoiceInfo{id:m.id,name:m.name},wav,transcript})
    }
    pub fn create(&self,name:&str,wav:&[u8],transcript:Option<&str>,consent:bool)->Result<VoiceInfo,String>{
        let name=text(name,80)?;
        let transcript=validate_reference(wav,transcript,consent)?;
        self.root(true)?;
        if self.list()?.len()>=MAX_VOICES{return Err("Remove one local voice before creating another.".into())}
        let mut bytes=[0u8;16];getrandom::fill(&mut bytes).map_err(|_|"Could not create voice identity.")?;
        let id=format!("clone-{}",bytes.iter().map(|b|format!("{b:02x}")).collect::<String>());
        let dest=self.root.join(&id);
        let stage=tempfile::tempdir_in(&self.root).map_err(|_|"Could not stage local voice.")?;
        let m=Metadata{version:1,id:id.clone(),name:name.clone(),transcript,size:wav.len(),sha256:format!("{:x}",Sha256::digest(wav))};
        for (filename,bytes) in [("voice.json",serde_json::to_vec(&m).map_err(|_|"Could not encode local voice.")?),("reference.wav",wav.to_vec())]{
            let mut opts=fs::OpenOptions::new();opts.write(true).create_new(true);
            #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt;opts.mode(0o600);}
            let mut file=opts.open(stage.path().join(filename)).map_err(|_|"Could not stage local voice.")?;
            file.write_all(&bytes).and_then(|_|file.sync_all()).map_err(|_|"Could not save local voice.")?;
        }
        if dest.exists(){return Err("Could not allocate a new local voice.".into())}
        fs::rename(stage.path(),dest).map_err(|_|"Could not save local voice.")?;
        Ok(VoiceInfo{id,name})
    }
    pub fn remove(&self,id:&str)->Result<(),String>{
        let dir=self.directory(id)?;
        for name in ["voice.json","reference.wav"]{
            let file=dir.join(name);
            if !safe(&file,true){return Err("Local voice files are inaccessible.".into())}
        }
        // Only the two known private files; never recursively delete an unknown path.
        for name in ["reference.wav","voice.json"]{
            fs::remove_file(dir.join(name)).map_err(|_|"Could not remove local voice.")?;
        }
        fs::remove_dir(dir).map_err(|_|"Could not remove local voice folder.")?;
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn wav()->Vec<u8>{
        let data=16_000*3*2;let mut w=Vec::new();
        w.extend(b"RIFF");w.extend(((data+36)as u32).to_le_bytes());w.extend(b"WAVEfmt ");w.extend(16u32.to_le_bytes());w.extend(1u16.to_le_bytes());w.extend(1u16.to_le_bytes());w.extend(16_000u32.to_le_bytes());w.extend(32_000u32.to_le_bytes());w.extend(2u16.to_le_bytes());w.extend(16u16.to_le_bytes());w.extend(b"data");w.extend((data as u32).to_le_bytes());w.resize(44+data,0);w
    }
    #[test]fn consent_scope_and_sample_are_local_and_deletable(){
        let folder=tempfile::tempdir().unwrap();
        let store=VoiceStore::new(folder.path().join("clones"));
        let sound=wav();
        assert!(store.create("Voice",&sound,None,false).is_err());
        assert!(store.create("Voice",b"not wave",None,true).is_err());
        let a=store.create("Voice",&sound,Some("Sample text"),true).unwrap();
        let b=store.create("Another",&sound,None,true).unwrap();
        assert_ne!(a.id,b.id);assert_eq!(store.get(&a.id).unwrap().wav,sound);
        assert!(store.get("../other").is_err());
        store.remove(&a.id).unwrap();assert!(store.get(&a.id).is_err());
        assert_eq!(store.list().unwrap()[0].id,b.id);
    }
}
