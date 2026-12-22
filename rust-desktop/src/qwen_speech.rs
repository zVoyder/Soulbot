//! Optional Qwen selection; staged assets must match a pin trusted by this build.
//! Builds without lock digests do not offer or launch Qwen.
use soulbot_core::{
    qwen_install::{verify_installed, PackageError, Selection},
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

fn runtime_lock(kind:Kind)->Option<&'static str>{
    if !cfg!(all(windows,target_arch="x86_64")){return None}
    match kind {Kind::Asr=>ASR_LOCK,Kind::Tts=>TTS_LOCK}
}
fn tier(profile:Profile)->&'static str{if profile==Profile::Quality{"quality"}else{"compact"}}
fn tier_name(profile:Profile)->&'static str{if profile==Profile::Quality{"1.7B"}else{"0.6B"}}
impl Choice {
    pub fn lookup(value:&str,kind:Kind)->Option<Self>{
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
        match self.speaker {
            Some(speaker)=>format!("qwen3-tts-{}-it-{}",tier(self.profile),speaker.to_ascii_lowercase()),
            None=>format!("qwen3-asr-{}",tier(self.profile)),
        }
    }
    pub fn title(self)->String {
        match self.speaker{
            Some(speaker)=>format!("Qwen3-TTS {} · {} (Italian)",tier_name(self.profile),speaker),
            None=>format!("Qwen3-ASR {} (multilingual)",tier_name(self.profile)),
        }
    }
    fn model_bytes(self)->u64 {
        match (self.kind,self.profile){
            (Kind::Asr,Profile::Quality)=>4_703_112_789,
            (Kind::Asr,Profile::Compact)=>1_880_618_159,
            (Kind::Tts,Profile::Quality)=>4_520_217_432,
            (Kind::Tts,Profile::Compact)=>2_498_386_873,
        }
    }
    fn selection(self)->Selection {Selection{kind:self.kind,profile:self.profile,device:Device::Cpu}}
    pub fn bytes(self)->u64 {self.model_bytes()}
}

pub struct ManagedSpeech {
    root:PathBuf,
    verified:Mutex<BTreeSet<String>>,
}
impl ManagedSpeech {
    pub fn new(root:PathBuf)->Self{Self{root,verified:Mutex::default()}}
    pub fn worker(&self,choice:Choice,cancel:&AtomicBool)->Result<QwenSpeechWorker,String>{
        let dir=verify_installed(&self.root,choice.selection(),runtime_lock(choice.kind),cancel)
            .map_err(|e|e.to_string())?;
        QwenSpeechWorker::new(dir).map_err(|e|e.to_string())
    }
    pub fn ready(&self,choice:Choice)->bool {
        self.verified.lock().map(|set|set.contains(&choice.id())).unwrap_or(false)
    }
    /// This is intentionally blocking and is only called on a background thread
    /// when the native Packages UI requests a fresh snapshot.
    pub fn refresh(&self,cancel:&AtomicBool)->Vec<Choice>{
        let mut choices=Vec::new();
        for kind in [Kind::Asr,Kind::Tts] {
            let Some(pin)=runtime_lock(kind) else{continue;};
            for profile in [Profile::Quality,Profile::Compact]{
                let selection=Selection{kind,profile,device:Device::Cpu};
                match verify_installed(&self.root,selection,Some(pin),cancel) {
                    Ok(_) if kind==Kind::Asr=>choices.push(Choice{kind,profile,speaker:None}),
                    Ok(_)=>choices.extend(SPEAKERS.iter().map(|&speaker|Choice{kind,profile,speaker:Some(speaker)})),
                    Err(PackageError::Cancelled)=>break,
                    Err(_)=>{}
                }
            }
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
