//! Optional Qwen selection; staged assets must match a pin trusted by this build.
//! Builds without lock digests do not offer or launch Qwen.
use soulbot_core::{
    qwen_install::{install_managed, installed_hint, verify_installed, PackageError, Selection},
    qwen_provider::{Device, Kind, Profile, QwenSpeechWorker, SPEAKERS},
};
use std::{collections::BTreeSet, path::PathBuf, sync::{Mutex, atomic::AtomicBool}};

#[derive(Clone, Copy)]
pub struct Choice {
    pub kind:Kind,
    pub profile:Profile,
    pub speaker:Option<&'static str>,
}
const ASR_LOCK:Option<&str>=option_env!("SOULBOT_QWEN_ASR_RUNTIME_LOCK_SHA256");
const TTS_LOCK:Option<&str>=option_env!("SOULBOT_QWEN_TTS_RUNTIME_LOCK_SHA256");
const CLONE_TESTED:Option<&str>=option_env!("SOULBOT_QWEN_CLONE_TESTED");

const ASR_COMPACT_TESTED:Option<&str>=option_env!("SOULBOT_QWEN_ASR_COMPACT_TESTED");
const ASR_QUALITY_TESTED:Option<&str>=option_env!("SOULBOT_QWEN_ASR_QUALITY_TESTED");
const TTS_COMPACT_TESTED:Option<&str>=option_env!("SOULBOT_QWEN_TTS_COMPACT_TESTED");
const TTS_QUALITY_TESTED:Option<&str>=option_env!("SOULBOT_QWEN_TTS_QUALITY_TESTED");
fn qualified(choice:Choice)->bool{
    match (choice.kind,choice.profile){
        (Kind::Asr,Profile::Compact)=>ASR_COMPACT_TESTED==Some("1"),
        (Kind::Asr,Profile::Quality)=>ASR_QUALITY_TESTED==Some("1"),
        (Kind::Tts,Profile::Compact)=>TTS_COMPACT_TESTED==Some("1"),
        (Kind::Tts,Profile::Quality)=>TTS_QUALITY_TESTED==Some("1"),
        (Kind::Tts,Profile::Clone)=>CLONE_TESTED==Some("1"),
        (Kind::Asr,Profile::Clone)=>false,
    }
}

fn runtime_lock(kind:Kind)->Option<&'static str>{
    if !cfg!(all(windows,target_arch="x86_64")){return None}
    match kind {Kind::Asr=>ASR_LOCK,Kind::Tts=>TTS_LOCK}
}
fn tier(profile:Profile)->&'static str{match profile{Profile::Quality=>"quality",Profile::Compact=>"compact",Profile::Clone=>"clone"}}
fn tier_name(profile:Profile)->&'static str{if profile==Profile::Compact{"0.6B"}else{"1.7B"}}
impl Choice {
    pub fn clone_base()->Self{Self{kind:Kind::Tts,profile:Profile::Clone,speaker:None}}
    pub fn lookup(value:&str,kind:Kind)->Option<Self>{
        if kind==Kind::Tts&&value==Self::clone_base().id(){return Some(Self::clone_base())}
        for profile in [Profile::Quality,Profile::Compact]{
            if kind==Kind::Asr{
                let choice=Self{kind,profile,speaker:None};
                if choice.id()==value{return Some(choice);}
            }else{
                for &speaker in SPEAKERS{
                    let choice=Self{kind,profile,speaker:Some(speaker)};
                    if choice.id()==value{return Some(choice);}
                }
            }
        }
        None
    }
    pub fn id(self)->String {
        if self.profile==Profile::Clone{return "qwen3-tts-base-1.7b".into()}
        match self.speaker {
            Some(speaker)=>format!("qwen3-tts-{}-it-{}",tier(self.profile),speaker.to_ascii_lowercase()),
            None=>format!("qwen3-asr-{}",tier(self.profile)),
        }
    }
    pub fn title(self)->String {
        if self.profile==Profile::Clone{return "Qwen3-TTS 1.7B Base · Voice Studio".into()}
        match self.speaker{
            Some(speaker)=>format!("Qwen3-TTS {} · {} (multilingual)",tier_name(self.profile),speaker),
            None=>format!("Qwen3-ASR {} (multilingual)",tier_name(self.profile)),
        }
    }
    fn model_bytes(self)->u64 {
        match (self.kind,self.profile){
            (Kind::Asr,Profile::Quality)=>4_703_112_789,
            (Kind::Asr,Profile::Compact)=>1_880_618_159,
            (Kind::Tts,Profile::Quality)=>4_520_217_432,
            (Kind::Tts,Profile::Compact)=>2_498_386_873,
            (Kind::Tts,Profile::Clone)=>4_544_228_181,
            (Kind::Asr,Profile::Clone)=>0,
        }
    }
    fn selection(self)->Selection {Selection{kind:self.kind,profile:self.profile,device:Device::Cpu}}
    pub fn bytes(self)->u64 {self.model_bytes()}
    pub fn download_key(self)->String {format!("qwen-{}-{}",if self.kind==Kind::Asr{"asr"}else{"tts"},tier(self.profile))}
    pub fn catalogue_title(self,installed:bool)->String{
        if !installed&&self.kind==Kind::Tts&&self.profile!=Profile::Clone{format!("Qwen3-TTS {} · 9 preset voices",tier_name(self.profile))}else{self.title()}
    }
    fn provider(self)->&'static str{if self.kind==Kind::Asr{"qwen-asr"}else{"qwen-tts"}}
}

pub struct ManagedSpeech {
    root:PathBuf,
    resources:Option<PathBuf>,
    verified:Mutex<BTreeSet<String>>,
}
impl ManagedSpeech {
    pub fn new(root:PathBuf,resources:Option<PathBuf>)->Self{Self{root,resources,verified:Mutex::default()}}
    fn bundled(&self,choice:Choice)->Option<PathBuf>{
        if !qualified(choice){return None}
        let _=runtime_lock(choice.kind)?;
        let dir=self.resources.as_ref()?.join("qwen").join(choice.provider()).join("cpu");
        if dir.join("runtime-manifest.json").is_file(){Some(dir)}else{None}
    }
    pub fn can_download(&self,choice:Choice)->bool{self.bundled(choice).is_some()}
    pub fn install(&self,choice:Choice,cancel:&AtomicBool,progress:impl FnMut(u64))->Result<(),String>{
        let dir=self.bundled(choice).ok_or("This release has no verified bundled Qwen runtime.")?;
        install_managed(&self.root,&dir,choice.selection(),runtime_lock(choice.kind),cancel,progress)?;
        if let Ok(mut set)=self.verified.lock(){
            if choice.kind==Kind::Asr||choice.profile==Profile::Clone{set.insert(choice.id());}
            else{for &speaker in SPEAKERS{set.insert(Choice{speaker:Some(speaker),..choice}.id());}}
        }
        Ok(())
    }
    pub fn catalogue(&self)->Vec<Choice>{
        let mut out=Vec::new();
        for kind in [Kind::Asr,Kind::Tts]{
            for profile in [Profile::Quality,Profile::Compact]{
                let first=Choice{kind,profile,speaker:if kind==Kind::Tts{SPEAKERS.first().copied()}else{None}};
                let available=self.ready(first);
                if available&&kind==Kind::Tts{out.extend(SPEAKERS.iter().map(|&speaker|Choice{speaker:Some(speaker),..first}));}
                else if available||self.can_download(first){out.push(first);}
            }
        }
        let clone=Choice::clone_base();if self.can_download(clone)||self.ready(clone){out.push(clone);}
        out
    }
    pub fn worker(&self,choice:Choice,cancel:&AtomicBool)->Result<QwenSpeechWorker,String>{
        if !qualified(choice){return Err("This Qwen profile is not verified for this release.".into())}
        let dir=verify_installed(&self.root,choice.selection(),runtime_lock(choice.kind),cancel)
            .map_err(|e|e.to_string())?;
        QwenSpeechWorker::new(dir).map_err(|e|e.to_string())
    }
    pub fn refresh_clone(&self,cancel:&AtomicBool)->bool{
        let clone=Choice::clone_base();
        if !qualified(clone)||verify_installed(&self.root,clone.selection(),runtime_lock(clone.kind),cancel).is_err(){return false}
        if let Ok(mut set)=self.verified.lock(){set.insert(clone.id());}
        true
    }
    pub fn ready(&self,choice:Choice)->bool {
        // Inventory/automatic selection may see a present managed package
        // without expensive full hashing. Worker construction always performs
        // verify_installed; a damaged package cannot execute.
        qualified(choice)&&installed_hint(&self.root,choice.selection(),runtime_lock(choice.kind))
    }
    /// This is intentionally blocking and is only called on a background thread
    /// when the native Packages UI requests a fresh snapshot.
    pub fn refresh(&self,cancel:&AtomicBool)->Vec<Choice>{
        let mut choices=Vec::new();
        for kind in [Kind::Asr,Kind::Tts] {
            let Some(pin)=runtime_lock(kind) else{continue;};
            for profile in [Profile::Quality,Profile::Compact]{
                if !qualified(Choice{kind,profile,speaker:None}){continue;}
                let selection=Selection{kind,profile,device:Device::Cpu};
                match verify_installed(&self.root,selection,Some(pin),cancel) {
                    Ok(_) if kind==Kind::Asr=>choices.push(Choice{kind,profile,speaker:None}),
                    Ok(_)=>choices.extend(SPEAKERS.iter().map(|&speaker|Choice{kind,profile,speaker:Some(speaker)})),
                    Err(PackageError::Cancelled)=>break,
                    Err(_)=>{}
                }
            }
        }
        let clone=Choice::clone_base();
        if qualified(clone)&&verify_installed(&self.root,clone.selection(),runtime_lock(clone.kind),cancel).is_ok(){
            choices.push(clone);
        }
        if let Ok(mut set)=self.verified.lock(){*set=choices.iter().map(|choice|choice.id()).collect();}
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_ids_are_exact_and_fixed_to_supported_capabilities(){
        let id="qwen3-tts-quality-it-uncle_fu";
        let choice=Choice::lookup(id,Kind::Tts).unwrap();
        assert_eq!(choice.speaker,Some("Uncle_Fu"));
        assert!(Choice::lookup(id,Kind::Asr).is_none());
        assert!(Choice::lookup("qwen3-tts-quality-it-custom",Kind::Tts).is_none());
        assert!(Choice::lookup("qwen3-asr-compact",Kind::Asr).is_some());
    }
}
