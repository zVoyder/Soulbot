use crate::update_service::ActivityLease;
use crate::qwen_speech::{Choice, ManagedSpeech};
use crate::bundled_engines::EnginePaths;
use serde::Serialize;
use soulbot_core::{
    catalogue::{InstallStatus, InstalledModel, ModelCatalogue, ModelKind, ModelPackage},
    profiles::{Profile, ProfileDraft, ProfileSnapshot, ProfileStore, PortableCharacter, PortableNote, PortableOwnerMemory},
    qwen_provider::{Kind as SpeechKind, QwenSpeechWorker, SPEAKERS},
    voice_clone::{VoiceStore,VoiceInfo,VoiceReference,is_clone_id},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, WebviewWindow};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelView {
    id: String,
    kind: &'static str,
    title: String,
    license: String,
    bytes: u64,
    status: &'static str,
    received_bytes: Option<u64>,
    message: Option<String>,
    routing_preset: Option<String>,
    languages: Vec<String>,
}
struct Download {
    cancel: Arc<AtomicBool>,
    received: u64,
}
#[derive(Serialize)]
pub struct VoiceStudioSnapshot{pub available:bool,voices:Vec<VoiceInfo>,message:String}
pub struct Library {
    profiles: Mutex<ProfileStore>,
    catalogue: ModelCatalogue,
    models_dir: PathBuf,
    speech: ManagedSpeech,
    native_bin:Option<PathBuf>,
    linnet_bin:Option<PathBuf>,
    pocket_bin:Option<PathBuf>,
    native_accelerated:Option<PathBuf>,
    native_cache:PathBuf,
    voices:Mutex<VoiceStore>,
    downloads: Mutex<HashMap<String, Download>>,
    failures: Mutex<HashMap<String, String>>,
}
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
pub const POCKET_PACK:&str="pocket-tts-it-giovanni";
pub const LINNET_PACK:&str="linnet-en-35m";
pub fn linnet_speaker(id:&str)->Option<&'static str>{match id{"linnet-en-f1"=>Some("f1"),"linnet-en-m1"=>Some("m1"),_=>None}}
pub const NATIVE_TTS_PACK:&str="qwen-native-tts-0.6b-q4";
pub const NATIVE_BASE_PACK:&str="qwen-native-tts-base-1.7b-q4";
pub const LLAMA_CLONE_PACK:&str="qwen3-tts-llama-base-1.7b-q4";
pub const NATIVE_ASR_PACK:&str="qwen3-asr-native-0.6b-q8";
pub fn native_speaker(id:&str)->Option<&'static str>{
    SPEAKERS.iter().copied().find(|speaker|id==format!("qwen-native-fast-{}",speaker.to_ascii_lowercase()))
}
fn native_voice_id(speaker:&str)->String{format!("qwen-native-fast-{}",speaker.to_ascii_lowercase())}
fn kind_name(kind: ModelKind) -> &'static str {
    match kind {
        ModelKind::Llm => "llm",
        ModelKind::Stt => "stt",
        ModelKind::Tts => "tts",
    }
}
impl Library {
    pub fn open(root: PathBuf, resources:Option<PathBuf>) -> Result<Self, String> {
        let mut profiles=ProfileStore::open(root.join("characters.json"))?;
        profiles.seed_souly(include_bytes!("../assets/soul-mascot.png"))?;
        let engines=resources.as_ref().and_then(|path|EnginePaths::from_resources(path).ok());
        let native_bin=if option_env!("SOULBOT_NATIVE_QWENTTS_TESTED")==Some("1"){
            engines.as_ref().and_then(|paths|paths.native_tts.clone())
        }else{None};
        let linnet_bin=if option_env!("SOULBOT_LINNET_TESTED")==Some("1"){engines.as_ref().and_then(|paths|paths.linnet.clone())}else{None};
        let pocket_bin=if option_env!("SOULBOT_POCKET_TTS_TESTED")==Some("1"){engines.as_ref().and_then(|paths|paths.pocket.clone())}else{None};
        let native_accelerated=engines.and_then(|paths|paths.native_tts_accelerated);
        Ok(Self {
            profiles: Mutex::new(profiles),
            catalogue: ModelCatalogue::bundled().map_err(|e| e.to_string())?,
            models_dir: root.join("models"),
            speech: ManagedSpeech::new(root.join("speech-providers"),resources),
            native_bin,linnet_bin,pocket_bin,native_accelerated,native_cache:root.join("native-speech-cache"),
            voices:Mutex::new(VoiceStore::new(root.join("voice-studio"))),
            downloads: Mutex::default(),
            failures: Mutex::default(),
        })
    }
    pub fn characters(&self) -> ProfileSnapshot {
        locked(&self.profiles).snapshot()
    }
    pub fn profile(&self,id:&str)->Result<Profile,String>{
        locked(&self.profiles).snapshot().items.into_iter().find(|p|p.id==id).ok_or_else(||"Companion not found.".into())
    }
    pub fn import_character(&self,data:PortableCharacter,
        prepare_memory:impl FnOnce(&Profile,Option<&[PortableNote]>,Option<&PortableOwnerMemory>)->Result<(),String>)->Result<ProfileSnapshot,String>{
        // Known portable choices can be restored before their packages are installed.
        for (requested,kind) in [(&data.model_id,ModelKind::Llm),(&data.stt_id,ModelKind::Stt),(&data.voice_id,ModelKind::Tts)]{
            if let Some(id)=requested.as_ref().filter(|v|!v.is_empty()){
                if matches!(id.as_str(),NATIVE_TTS_PACK|NATIVE_BASE_PACK|LLAMA_CLONE_PACK|LINNET_PACK){return Err("Choose a voice preset instead of an engine package.".into())}
                if id==NATIVE_ASR_PACK&&!self.native_asr_enabled(){return Err("This release has no verified native Qwen ASR engine.".into())}
        if id==LLAMA_CLONE_PACK&&!self.llama_clone_enabled(){return Err("This release has no qualified llama.cpp cloning engine.".into())}
                if kind==ModelKind::Llm&&soulbot_core::ollama::selected_model(id).is_some(){continue;}
                let qwen=match kind{
                    ModelKind::Stt=>Choice::lookup(id,SpeechKind::Asr).is_some(),
                    ModelKind::Tts=>Choice::lookup(id,SpeechKind::Tts).is_some(),
                    ModelKind::Llm=>false,
                };
                if !(qwen||kind==ModelKind::Tts&&(native_speaker(id).is_some()||linnet_speaker(id).is_some()))&&!self.catalogue.package(id).is_some_and(|p|p.kind==kind){
                    return Err("The companion references an unknown package. Update Soulbot before importing.".into())
                }
            }
        }
        locked(&self.profiles).import_portable(data,prepare_memory)
    }
    pub fn active(&self) -> Option<Profile> {
        locked(&self.profiles).active().cloned()
    }
    pub fn save(&self, draft: ProfileDraft) -> Result<ProfileSnapshot, String> {
        for (requested, kind) in [(&draft.model_id, ModelKind::Llm), (&draft.stt_id, ModelKind::Stt), (&draft.voice_id, ModelKind::Tts)] {
            if let Some(id) = requested.as_ref().filter(|v| !v.is_empty()) {
                if id==NATIVE_ASR_PACK&&!self.native_asr_enabled(){return Err("This release has no verified native Qwen ASR engine.".into())}
        if id==LLAMA_CLONE_PACK&&!self.llama_clone_enabled(){return Err("This release has no qualified llama.cpp cloning engine.".into())}
                if id==POCKET_PACK&&self.pocket_bin.is_none(){return Err("This release has no verified Pocket TTS engine.".into())}
                if kind==ModelKind::Tts&&linnet_speaker(id).is_some(){
                    if !self.linnet_ready(){return Err("Install the verified Linnet English voice package first.".into())}continue;
                }
                if kind==ModelKind::Tts&&native_speaker(id).is_some(){
                    if !self.native_ready(){return Err("Install the verified Native Qwen fast voice package first.".into())}
                    continue;
                }
                if matches!(id.as_str(),NATIVE_TTS_PACK|NATIVE_BASE_PACK|LLAMA_CLONE_PACK|LINNET_PACK){return Err("Choose a preset or a saved Voice Studio voice, not the engine package.".into())}
                if kind==ModelKind::Tts&&is_clone_id(id){
                    if !(self.llama_clone_ready()||self.native_base_ready()||self.speech.ready(Choice::clone_base()))||!locked(&self.voices).list()?.iter().any(|v|v.id==*id){
                        return Err("Choose an existing Voice Studio voice and install its Base package.".into())
                    }
                    continue;
                }
                if id.as_str()==Choice::clone_base().id().as_str(){return Err("Create or choose an actual cloned voice in Voice Studio.".into())}
                if kind==ModelKind::Llm&&soulbot_core::ollama::selected_model(id).is_some(){continue;}
                let qwen = match kind {
                    ModelKind::Stt => Choice::lookup(id, SpeechKind::Asr),
                    ModelKind::Tts => Choice::lookup(id, SpeechKind::Tts),
                    ModelKind::Llm => None,
                };
                if !self.catalogue.package(id).is_some_and(|p| p.kind == kind)
                    && !qwen.is_some_and(|choice| self.speech.ready(choice)||self.speech.can_download(choice)) {
                    return Err("Choose models and a voice from the appropriate catalogue section.".into());
                }
            }
        }
        locked(&self.profiles).save(draft)
    }
    pub fn activate(&self, id: &str) -> Result<ProfileSnapshot, String> {
        locked(&self.profiles).activate(id)
    }
    pub fn delete(&self,id:&str)->Result<ProfileSnapshot,String>{
        locked(&self.profiles).delete(id)
    }
    pub fn avatar(&self, id: &str, data: Option<&[u8]>) -> Result<ProfileSnapshot, String> {
        locked(&self.profiles).avatar(id, data)
    }
    pub fn models(&self) -> Vec<ModelView> {
        let mut items = self.catalogue.packages().iter().filter(|package|match package.id.as_str(){NATIVE_TTS_PACK=>self.native_bin.is_some(),NATIVE_BASE_PACK=>self.native_base_enabled(),NATIVE_ASR_PACK=>self.native_asr_enabled(),LLAMA_CLONE_PACK=>self.llama_clone_enabled(),LINNET_PACK=>self.linnet_bin.is_some(),POCKET_PACK=>self.pocket_bin.is_some(),_=>true}).map(|package| self.view(package)).collect::<Vec<_>>();
        if self.linnet_ready(){items.extend(["f1","m1"].iter().map(|speaker|self.linnet_view(speaker)));}
        if self.native_ready(){
            items.extend(SPEAKERS.iter().map(|&speaker|self.native_view(speaker)));
        }
        items.extend(self.speech.catalogue().into_iter().map(|choice|self.qwen_view(choice)));
        if self.llama_clone_ready()||self.native_base_ready()||self.speech.ready(Choice::clone_base()){
            if let Ok(voices)=locked(&self.voices).list(){
                items.extend(voices.into_iter().map(|v|ModelView{id:v.id,kind:"tts",title:format!("{} · Local cloned voice",v.name),
                    license:"Private local voice".into(),bytes:0,status:"installed",received_bytes:None,message:None,routing_preset:None,languages:Vec::new()}));
            }
        }
        let ollama=soulbot_core::ollama::models();
        let info=match ollama.as_ref(){Ok(models) if !models.is_empty()=>"Local Ollama is connected. Select any installed Ollama model below.",
            Ok(_)=>"Ollama connected. Add a local model in Ollama, then refresh Packages.",
            Err(_)=>"Install/start Ollama from ollama.com/download, add a local model, then refresh Packages."};
        items.push(ModelView{id:"ollama-engine".into(),kind:"llm",title:"Ollama · local engine".into(),
            license:"Managed externally".into(),bytes:0,status:"external",received_bytes:None,message:Some(info.into()),routing_preset:None,languages:Vec::new()});
        if let Ok(models)=ollama{
            items.extend(models.into_iter().map(|model|ModelView{id:model.id(),kind:"llm",title:format!("Ollama · {}",model.name),
                license:"Managed by local Ollama".into(),bytes:model.bytes,status:"installed",received_bytes:None,
                message:Some("Local Ollama model; installation and removal are managed by Ollama.".into()),routing_preset:None,languages:Vec::new()}));
        }
        items
    }
    pub fn pocket_ready(&self)->bool{self.pocket_bin.is_some()&&matches!(self.catalogue.status(&self.models_dir,POCKET_PACK),Ok(InstallStatus::Installed))}
    pub fn pocket_engine(&self,cancel:&AtomicBool)->Result<(PathBuf,InstalledModel,PathBuf),String>{
        let exe=self.pocket_bin.clone().ok_or("This release has no verified Pocket TTS engine.")?;
        let pack=self.resolve(POCKET_PACK,ModelKind::Tts,cancel)?;
        std::fs::create_dir_all(&self.native_cache).map_err(|_|"Could not prepare local voice cache.")?;
        Ok((exe,pack,self.native_cache.clone()))
    }
    pub fn linnet_ready(&self)->bool{self.linnet_bin.is_some()&&matches!(self.catalogue.status(&self.models_dir,LINNET_PACK),Ok(InstallStatus::Installed))}
    fn linnet_view(&self,speaker:&str)->ModelView{
        ModelView{id:format!("linnet-en-{speaker}"),kind:"tts",title:format!("Linnet · {} (English, streaming)",if speaker=="f1"{"Female"}else{"Male"}),license:"Apache-2.0".into(),bytes:0,status:"installed",received_bytes:None,message:None,routing_preset:Some("fast".into()),languages:vec!["en".into()]}
    }
    pub fn linnet_engine(&self,cancel:&AtomicBool)->Result<(PathBuf,PathBuf,PathBuf,PathBuf),String>{
        let exe=self.linnet_bin.clone().ok_or("This release has no verified Linnet voice engine.")?;
        let pack=self.resolve(LINNET_PACK,ModelKind::Tts,cancel)?;
        let tokenizer=pack.config_file.ok_or("Linnet tokenizer missing.")?;
        std::fs::create_dir_all(&self.native_cache).map_err(|_|"Could not prepare local voice cache.")?;
        Ok((exe,pack.primary_model,tokenizer,self.native_cache.clone()))
    }
    pub fn llama_clone_enabled(&self)->bool{option_env!("SOULBOT_LLAMA_CLONE_TESTED")==Some("1")}
    pub fn llama_clone_ready(&self)->bool{self.llama_clone_enabled()&&matches!(self.catalogue.status(&self.models_dir,LLAMA_CLONE_PACK),Ok(InstallStatus::Installed))}
    pub fn native_asr_enabled(&self)->bool{option_env!("SOULBOT_NATIVE_ASR_TESTED")==Some("1")}
    pub fn native_asr_ready(&self)->bool{
        self.native_asr_enabled()&&matches!(self.catalogue.status(&self.models_dir,NATIVE_ASR_PACK),Ok(InstallStatus::Installed))
    }
    pub fn native_ready(&self)->bool {self.native_bin.is_some()&&matches!(self.catalogue.status(&self.models_dir,NATIVE_TTS_PACK),Ok(InstallStatus::Installed))}
    fn native_base_enabled(&self)->bool{self.native_bin.is_some()&&option_env!("SOULBOT_NATIVE_QWENTTS_BASE_TESTED")==Some("1")}
    pub fn reference_clone_ready(&self)->bool{self.native_base_ready()||self.speech.ready(Choice::clone_base())}
    pub fn native_base_ready(&self)->bool{self.native_base_enabled()&&matches!(self.catalogue.status(&self.models_dir,NATIVE_BASE_PACK),Ok(InstallStatus::Installed))}
    fn native_view(&self,speaker:&str)->ModelView{
        ModelView{id:native_voice_id(speaker),kind:"tts",title:format!("Qwen Native · {speaker} (fast)") ,
            license:"Apache-2.0 (converted model)".into(),bytes:0,status:"installed",received_bytes:None,message:None,
            routing_preset:Some("fast".into()),languages:["it","en","zh","ja","ko","de","fr","ru","pt","es"].into_iter().map(str::to_owned).collect()}
    }
    pub fn native_engine(&self,cancel:&AtomicBool)->Result<(PathBuf,PathBuf,PathBuf,PathBuf),String>{
        self.native_engine_pack(NATIVE_TTS_PACK,cancel)
    }
    pub fn native_vulkan_executable(&self)->Option<PathBuf>{self.native_accelerated.clone()}
    pub fn native_base_engine(&self,cancel:&AtomicBool)->Result<(PathBuf,PathBuf,PathBuf,PathBuf),String>{
        if !self.native_base_ready(){return Err("Install the qualified Native Base clone package first.".into());}
        self.native_engine_pack(NATIVE_BASE_PACK,cancel)
    }
    fn native_engine_pack(&self,id:&str,cancel:&AtomicBool)->Result<(PathBuf,PathBuf,PathBuf,PathBuf),String>{
        let exe=self.native_bin.clone().ok_or("The native voice engine has not been qualified for this release.")?;
        let pack=self.resolve(id,ModelKind::Tts,cancel)?;
        let codec=pack.config_file.ok_or("Native voice tokenizer is missing.")?;
        // Directory belongs to app data; the worker independently validates ancestors.
        std::fs::create_dir_all(&self.native_cache).map_err(|_|"Cannot create the native voice cache.")?;
        Ok((exe,pack.primary_model,codec,self.native_cache.clone()))
    }
    pub fn studio_snapshot(&self)->Result<VoiceStudioSnapshot,String>{
        let native=self.native_base_ready();
        let available=self.llama_clone_ready()||native||self.speech.ready(Choice::clone_base());
        Ok(VoiceStudioSnapshot{available,voices:locked(&self.voices).list()?,
            message:if self.llama_clone_ready(){"Qualified llama.cpp Qwen Base engine ready. Voice cloning runs locally.".into()}else if native{"Native Qwen Base (Q4) engine ready; reference conditioning stays in memory during Talk.".into()}else if available{"Qwen Base quality engine ready. Voice cloning runs locally.".into()}else{"Install a verified Qwen3-TTS 1.7B Base package in Packages.".into()}})
    }
    pub fn studio_reference(&self,id:&str)->Result<VoiceReference,String>{locked(&self.voices).get(id)}
    pub fn studio_create(&self,name:&str,wav:&[u8],transcript:Option<&str>,consent:bool)->Result<VoiceStudioSnapshot,String>{
        locked(&self.voices).create(name,wav,transcript,consent)?;
        self.studio_snapshot()
    }
    pub fn studio_remove(&self,id:&str)->Result<VoiceStudioSnapshot,String>{
        if self.characters().items.iter().any(|p|p.voice_id.as_deref()==Some(id)){
            return Err("Choose a different voice for every companion using this voice before removing it.".into());
        }
        locked(&self.voices).remove(id)?;
        self.studio_snapshot()
    }
    fn qwen_choice(id:&str)->Option<Choice>{Choice::lookup(id,SpeechKind::Asr).or_else(||Choice::lookup(id,SpeechKind::Tts))}
    fn qwen_view(&self,choice:Choice)->ModelView{
        let key=choice.download_key();
        let received=locked(&self.downloads).get(&key).map(|job|job.received);
        let message=locked(&self.failures).get(&key).cloned();
        let installed=self.speech.ready(choice);
        ModelView{id:choice.id(),title:choice.catalogue_title(installed),
            kind:if choice.kind==SpeechKind::Asr{"stt"}else{"tts"},license:"Apache-2.0 (model)".into(),
            bytes:choice.bytes(),status:if received.is_some(){"downloading"}else if installed{"installed"}
                else if message.is_some(){"error"}else{"available"},
            received_bytes:received,message,routing_preset:None,
            languages:if choice.kind==SpeechKind::Tts{["zh","en","ja","ko","de","fr","ru","pt","es","it"].into_iter().map(str::to_owned).collect()}else{Vec::new()}}
    }
    fn publish_qwen(&self,window:&WebviewWindow,choice:Choice){
        for item in self.speech.catalogue().into_iter().filter(|item|item.download_key()==choice.download_key()){
            let _=window.emit_to(tauri::EventTarget::webview_window(super::MAIN_WINDOW),"soulbot:model-update",self.qwen_view(item));
        }
    }
    fn start_qwen(self:&Arc<Self>,window:WebviewWindow,choice:Choice,activity:ActivityLease)->Result<(),String>{
        if !self.speech.can_download(choice){return Err("This optional Qwen runtime is not bundled in this release.".into());}
        let key=choice.download_key();
        let cancel=Arc::new(AtomicBool::new(false));
        {
            let mut active=locked(&self.downloads);
            if active.contains_key(&key)||self.speech.ready(choice){return Ok(())}
            // A single Qwen install at a time; all preset voices share weights.
            if active.len()>=2||active.keys().any(|k|k.starts_with("qwen-")){
                return Err("Wait for the current package download or cancel it first.".into());
            }
            active.insert(key.clone(),Download{cancel:cancel.clone(),received:0});
        }
        locked(&self.failures).remove(&key);
        self.publish_qwen(&window,choice);
        let library=self.clone();
        tauri::async_runtime::spawn_blocking(move||{
            let _activity=activity;
            let mut last=Instant::now();
            let result=library.speech.install(choice,&cancel,|received|{
                if let Some(job)=locked(&library.downloads).get_mut(&key){job.received=received;}
                if last.elapsed()>=Duration::from_millis(160){last=Instant::now();library.publish_qwen(&window,choice);}
            });
            if let Err(error)=result{
                if !cancel.load(Ordering::Acquire){locked(&library.failures).insert(key.clone(),error);}
            }
            locked(&library.downloads).remove(&key);
            library.publish_qwen(&window,choice);
        });
        Ok(())
    }
    pub fn qwen_worker(&self, choice:Choice, cancel:&AtomicBool) -> Result<QwenSpeechWorker,String> {
        self.speech.worker(choice,cancel)
    }
    fn view(&self, pkg: &ModelPackage) -> ModelView {
        let receipt = locked(&self.downloads)
            .get(&pkg.id)
            .map(|job| job.received);
        let mut message = locked(&self.failures).get(&pkg.id).cloned();
        let status = if receipt.is_some() {
            "downloading"
        } else {
            match self.catalogue.status(&self.models_dir, &pkg.id) {
                Ok(InstallStatus::Installed) => "installed",
                Ok(InstallStatus::NotInstalled) if message.is_none() => "available",
                _ => {
                    if message.is_none() {
                        message = Some("The installed pack is incomplete or inaccessible.".into());
                    }
                    "error"
                }
            }
        };
        ModelView {
            id: pkg.id.clone(),
            kind: kind_name(pkg.kind),
            title: pkg.title.clone(),
            license: pkg.license.clone(),
            bytes: pkg.total_bytes(),
            status,
            received_bytes: receipt,
            message,
            routing_preset: pkg.routing_preset.clone(),
            languages: pkg.languages.clone(),
        }
    }
    fn publish(&self, window: &WebviewWindow, id: &str) {
        if let Some(pkg) = self.catalogue.package(id) {
            let _ = window.emit_to(
                tauri::EventTarget::webview_window(super::MAIN_WINDOW),
                "soulbot:model-update",
                self.view(pkg),
            );
            if id==LINNET_PACK&&self.linnet_ready(){for speaker in ["f1","m1"]{let _=window.emit_to(tauri::EventTarget::webview_window(super::MAIN_WINDOW),"soulbot:model-update",self.linnet_view(speaker));}}
            if id==NATIVE_TTS_PACK&&self.native_ready(){
                for &speaker in SPEAKERS{
                    let _=window.emit_to(tauri::EventTarget::webview_window(super::MAIN_WINDOW),"soulbot:model-update",self.native_view(speaker));
                }
            }
        }
    }
    pub fn start(self: &Arc<Self>, window: WebviewWindow, id: String, activity: ActivityLease) -> Result<(), String> {
        if let Some(choice)=Self::qwen_choice(&id){return self.start_qwen(window,choice,activity);}
        if id==POCKET_PACK&&self.pocket_bin.is_none(){return Err("This release has no verified Pocket TTS engine.".into())}
        if id==LINNET_PACK&&self.linnet_bin.is_none(){return Err("This release has no verified Linnet voice engine.".into())}
        if (id==NATIVE_TTS_PACK&&self.native_bin.is_none())||(id==NATIVE_BASE_PACK&&!self.native_base_enabled()){return Err("This release has no verified native Qwen engine.".into())}
        if id==NATIVE_ASR_PACK&&!self.native_asr_enabled(){return Err("This release has no verified native Qwen ASR engine.".into())}
        if id==LLAMA_CLONE_PACK&&!self.llama_clone_enabled(){return Err("This release has no qualified llama.cpp cloning engine.".into())}
        if self.catalogue.package(&id).is_none() {
            return Err("Choose a model from the Soulbot catalogue.".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = locked(&self.downloads);
            if active.contains_key(&id) || matches!(self.catalogue.status(&self.models_dir, &id), Ok(InstallStatus::Installed)) {
                return Ok(());
            }
            if active.len() >= 2 {
                return Err("Wait for a download to finish or cancel one first.".into());
            }
            active.insert(id.clone(), Download {cancel: cancel.clone(), received: 0});
        }
        locked(&self.failures).remove(&id);
        self.publish(&window, &id);
        let library = self.clone();
        let _worker = tauri::async_runtime::spawn_blocking(move || {
            let _activity = activity;
            let mut last = Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now);
            let result = library.catalogue.install(&library.models_dir, &id, &cancel, |progress| {
                if let Some(job) = locked(&library.downloads).get_mut(&id) {
                    job.received = progress.downloaded_bytes;
                }
                if last.elapsed() >= Duration::from_millis(160) {
                    last = Instant::now();
                    library.publish(&window, &id);
                }
            });
            if result.is_err() && !cancel.load(Ordering::Acquire) {
                locked(&library.failures).insert(id.clone(), "Download failed or could not be verified.".into());
            }
            locked(&library.downloads).remove(&id);
            library.publish(&window, &id);
        });
        Ok(())
    }
    pub fn cancel(&self, id: &str) -> Result<(), String> {
        if let Some(choice)=Self::qwen_choice(id){
            if let Some(job)=locked(&self.downloads).get(&choice.download_key()){job.cancel.store(true,Ordering::Release);}
            return Ok(())
        }
        if self.catalogue.package(id).is_none() {
            return Err("Model is not in the catalogue.".into());
        }
        if let Some(job) = locked(&self.downloads).get(id) {
            job.cancel.store(true, Ordering::Release);
        }
        Ok(())
    }
    pub fn stop_downloads(&self) {
        for job in locked(&self.downloads).values() {
            job.cancel.store(true, Ordering::Release);
        }
    }
    pub fn resolve(&self,id:&str,kind:ModelKind,cancel:&AtomicBool)->Result<InstalledModel,String>{
        if id==POCKET_PACK&&self.pocket_bin.is_none(){return Err("This release has no verified Pocket TTS engine.".into())}
        if id==LINNET_PACK&&self.linnet_bin.is_none(){return Err("This release has no verified Linnet voice engine.".into())}
        if id==NATIVE_ASR_PACK&&!self.native_asr_enabled(){return Err("This release has no verified native Qwen ASR engine.".into())}
        if id==LLAMA_CLONE_PACK&&!self.llama_clone_enabled(){return Err("This release has no qualified llama.cpp cloning engine.".into())}
        let package=self.catalogue.package(id).ok_or("The selected model is no longer in the catalogue.")?;
        if package.kind!=kind{return Err("The selected model has the wrong type.".into());}
        self.catalogue.resolve_cancellable(&self.models_dir,id,cancel).map_err(|_|format!("Install or repair {} from Models before starting Talk.", package.title))
    }
    /// Only stable package IDs, never private content, identify the ready-engine set.
    pub(crate) fn companion_package_signature(&self)->Vec<String>{
        // A warm identity probe must never invoke models(), which refreshes and
        // SHA-verifies the entire Python runtime and model inventory. Setup still
        // resolves the chosen packages with pinned hashes on the blocking worker.
        // In-app installations (including optional Qwen packages) explicitly
        // invalidate the companion before download; ready Python choices are
        // deliberately excluded here so a concurrent UI inventory refresh
        // cannot change the key underneath a valid warm runtime.
        let mut ids=self.catalogue.packages().iter()
            .filter(|package|matches!(self.catalogue.status(&self.models_dir,&package.id),Ok(InstallStatus::Installed)))
            .map(|package|package.id.clone()).collect::<Vec<_>>();
        ids.sort_unstable();ids.dedup();ids
    }

    pub fn installed_llms(&self) -> impl Iterator<Item = &ModelPackage> {
        self.catalogue.packages().iter().filter(|package| {
            package.kind == ModelKind::Llm
                && matches!(self.catalogue.status(&self.models_dir, &package.id), Ok(InstallStatus::Installed))
        })
    }

    pub fn installed_default(&self,kind:ModelKind,cancel:&AtomicBool)->Result<Option<InstalledModel>,String>{
        if let Some(pkg)=self.catalogue.packages().iter().find(|p|p.kind==kind&&!matches!(p.id.as_str(),NATIVE_TTS_PACK|NATIVE_BASE_PACK|LLAMA_CLONE_PACK|LINNET_PACK|POCKET_PACK)
            &&matches!(self.catalogue.status(&self.models_dir,&p.id),Ok(InstallStatus::Installed))){
            self.resolve(&pkg.id,kind,cancel).map(Some)
        }else{Ok(None)}
    }

    pub fn automatic_piper_voice(&self, language:Option<&str>,cancel:&AtomicBool)->Result<Option<InstalledModel>,String>{
        for package in self.catalogue.packages().iter().filter(|p|p.kind==ModelKind::Tts &&
            !matches!(p.id.as_str(),NATIVE_TTS_PACK|NATIVE_BASE_PACK|LLAMA_CLONE_PACK|LINNET_PACK|POCKET_PACK) &&
            language.is_none_or(|lang|p.languages.iter().any(|tag|tag.split('-').next()==Some(lang)))) {
            if matches!(self.catalogue.status(&self.models_dir,&package.id),Ok(InstallStatus::Installed)){
                match self.resolve(&package.id,ModelKind::Tts,cancel){
                    Ok(voice)=>return Ok(Some(voice)),
                    Err(error) if cancel.load(Ordering::Acquire)=>return Err(error),
                    Err(_)=>continue,
                }
            }
        }
        Ok(None)
    }
    pub fn automatic_qwen_voice(&self,speaker:&'static str)->Option<Choice>{
        let choice=Choice{kind:SpeechKind::Tts,profile:soulbot_core::qwen_provider::Profile::Compact,speaker:Some(speaker)};
        self.speech.ready(choice).then_some(choice)
    }

    pub fn automatic_qwen_asr(&self)->Option<Choice> {
        // Keep a qualified installed Turbo as the fast quality route. Compact
        // Qwen wins over Whisper Base when the full local provider is verified.
        if matches!(self.catalogue.status(&self.models_dir,"whisper-large-v3-turbo-q5"),Ok(InstallStatus::Installed)){return None;}
        let choice=Choice::lookup("qwen3-asr-compact",SpeechKind::Asr)?;
        self.speech.ready(choice).then_some(choice)
    }

    pub fn transcription_default(&self, cancel:&AtomicBool) -> Result<Option<InstalledModel>, String> {
        // Quality is deliberately not an automatic fallback: it can be much slower
        // on CPU, and must be chosen in Characters after its explicit download.
        for id in ["whisper-large-v3-turbo-q5", "whisper-base-multilingual"] {
            if matches!(self.catalogue.status(&self.models_dir, id), Ok(InstallStatus::Installed)) {
                match self.resolve(id, ModelKind::Stt, cancel) {
                    Ok(installed) => return Ok(Some(installed)),
                    Err(error) if cancel.load(Ordering::Acquire) => return Err(error),
                    Err(_) => continue,
                }
            }
        }
        Ok(None)
    }
}
