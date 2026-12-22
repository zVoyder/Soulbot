use crate::update_service::ActivityLease;
use crate::qwen_speech::{Choice, ManagedSpeech};
use serde::Serialize;
use soulbot_core::{
    catalogue::{InstallStatus, InstalledModel, ModelCatalogue, ModelKind, ModelPackage},
    profiles::{Profile, ProfileDraft, ProfileSnapshot, ProfileStore, PortableCharacter, PortableNote},
    qwen_provider::{Kind as SpeechKind, QwenSpeechWorker},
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
pub struct Library {
    profiles: Mutex<ProfileStore>,
    catalogue: ModelCatalogue,
    models_dir: PathBuf,
    speech: ManagedSpeech,
    downloads: Mutex<HashMap<String, Download>>,
    failures: Mutex<HashMap<String, String>>,
}
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn kind_name(kind: ModelKind) -> &'static str {
    match kind {
        ModelKind::Llm => "llm",
        ModelKind::Stt => "stt",
        ModelKind::Tts => "tts",
    }
}
impl Library {
    pub fn open(root: PathBuf) -> Result<Self, String> {
        let mut profiles=ProfileStore::open(root.join("characters.json"))?;
        profiles.seed_souly(include_bytes!("../assets/soul-mascot.png"))?;
        Ok(Self {
            profiles: Mutex::new(profiles),
            catalogue: ModelCatalogue::bundled().map_err(|e| e.to_string())?,
            models_dir: root.join("models"),
            speech: ManagedSpeech::new(root.join("speech-providers")),
            downloads: Mutex::default(),
            failures: Mutex::default(),
        })
    }
    pub fn characters(&self) -> ProfileSnapshot {
        locked(&self.profiles).snapshot()
    }
    pub fn profile(&self,id:&str)->Result<Profile,String>{
        locked(&self.profiles).snapshot().items.into_iter().find(|p|p.id==id).ok_or_else(||"Character not found.".into())
    }
    pub fn import_character(&self,data:PortableCharacter,
        prepare_memory:impl FnOnce(&Profile,Option<&[PortableNote]>)->Result<(),String>)->Result<ProfileSnapshot,String>{
        // Known portable choices can be restored before their packages are installed.
        for (requested,kind) in [(&data.model_id,ModelKind::Llm),(&data.stt_id,ModelKind::Stt),(&data.voice_id,ModelKind::Tts)]{
            if let Some(id)=requested.as_ref().filter(|v|!v.is_empty()){
                let qwen=match kind{
                    ModelKind::Stt=>Choice::lookup(id,SpeechKind::Asr).is_some(),
                    ModelKind::Tts=>Choice::lookup(id,SpeechKind::Tts).is_some(),
                    ModelKind::Llm=>false,
                };
                if !qwen&&!self.catalogue.package(id).is_some_and(|p|p.kind==kind){
                    return Err("The character references an unknown package. Update Soulbot before importing.".into())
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
                let qwen = match kind {
                    ModelKind::Stt => Choice::lookup(id, SpeechKind::Asr),
                    ModelKind::Tts => Choice::lookup(id, SpeechKind::Tts),
                    ModelKind::Llm => None,
                };
                if !self.catalogue.package(id).is_some_and(|p| p.kind == kind)
                    && !qwen.is_some_and(|choice| self.speech.ready(choice)) {
                    return Err("Choose models and a voice from the appropriate catalogue section.".into());
                }
            }
        }
        locked(&self.profiles).save(draft)
    }
    pub fn activate(&self, id: &str) -> Result<ProfileSnapshot, String> {
        locked(&self.profiles).activate(id)
    }
    pub fn avatar(&self, id: &str, data: Option<&[u8]>) -> Result<ProfileSnapshot, String> {
        locked(&self.profiles).avatar(id, data)
    }
    pub fn models(&self) -> Vec<ModelView> {
        let mut items = self.catalogue.packages().iter().map(|package| self.view(package)).collect::<Vec<_>>();
        items.extend(self.speech.refresh(&AtomicBool::new(false)).into_iter().map(|choice| ModelView {
            id:choice.id(), title:choice.title(),
            kind:if choice.kind==SpeechKind::Asr {"stt"} else {"tts"},
            license:"Apache-2.0 (model)".into(), bytes:choice.bytes(),
            status:"installed", received_bytes:None, message:None, routing_preset:None,
            languages:if choice.kind==SpeechKind::Tts {vec!["it-IT".into()]} else {Vec::new()},
        }));
        items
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
        }
    }
    pub fn start(self: &Arc<Self>, window: WebviewWindow, id: String, activity: ActivityLease) -> Result<(), String> {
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
        let package=self.catalogue.package(id).ok_or("The selected model is no longer in the catalogue.")?;
        if package.kind!=kind{return Err("The selected model has the wrong type.".into());}
        self.catalogue.resolve_cancellable(&self.models_dir,id,cancel).map_err(|_|format!("Install or repair {} from Models before starting Talk.", package.title))
    }
    pub fn installed_llms(&self) -> impl Iterator<Item = &ModelPackage> {
        self.catalogue.packages().iter().filter(|package| {
            package.kind == ModelKind::Llm
                && matches!(self.catalogue.status(&self.models_dir, &package.id), Ok(InstallStatus::Installed))
        })
    }

    pub fn installed_default(&self,kind:ModelKind,cancel:&AtomicBool)->Result<Option<InstalledModel>,String>{
        if let Some(pkg)=self.catalogue.packages().iter().find(|p|p.kind==kind
            &&matches!(self.catalogue.status(&self.models_dir,&p.id),Ok(InstallStatus::Installed))){
            self.resolve(&pkg.id,kind,cancel).map(Some)
        }else{Ok(None)}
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
