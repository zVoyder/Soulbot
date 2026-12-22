//! Host-side turn segmentation and local engine bridge for Discord voice.

use crate::voice::{GreetingAuthorization,VoiceEndpoint, VoiceFrame, SAMPLE_RATE};
use crate::social::{addressed,reciprocal,GreetingKind};
use songbird::input::{Input, RawAdapter};
use songbird::tracks::TrackHandle;
use soulbot_core::discord::{Snowflake, VoiceConsent, VoiceRoute};
use soulbot_core::{validate_wave, ChatMessage, TalkRuntime, TalkStage};
use std::collections::{BTreeMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Receiver;
use tokio::task::JoinHandle;

const MIN_VOICED: usize = SAMPLE_RATE as usize / 5;
const INTERRUPTION: usize = SAMPLE_RATE as usize * 60 / 1000;
const MAX_TURN: usize = SAMPLE_RATE as usize * 15;
const GAP: Duration = Duration::from_millis(650);
const TICK: Duration = Duration::from_millis(50);
const MAX_SPEAKERS: usize = 16;
const FOLLOWUP_WINDOW: Duration = Duration::from_secs(14);
const SAMPLE_CEILING: usize = SAMPLE_RATE as usize * 120 / 1000;
const RMS_GATE: f64 = 420.0;

/// Runs only on the Rust host. Event implementations should be nonblocking and
/// avoid retaining raw audio or sensitive text beyond current permissions.
pub trait VoiceTurnEvents: Send + Sync + 'static {
    fn stage(&self, _speaker: Snowflake, _stage: TalkStage) {}

    /// Recheck `authorization.consent_now()` before committing a transcript.
    /// Live-only speech may be observed in memory but never archived.
    fn transcript(&self, _authorization: &VoiceFrame, _text: &str) {}
}

pub struct VoiceTurnConfig {
    pub character_name: String,
    pub soul: String,
}

struct Segment {
    audio: Vec<i16>,
    voiced: usize,
    last_voice: Instant,
    last_packet: Instant,
    contiguous_voice: usize,
}

impl Segment {
    fn new(now: Instant) -> Self {
        Self {
            audio: Vec::new(),
            voiced: 0,
            last_voice: now,
            last_packet: now,
            contiguous_voice: 0,
        }
    }

    /// The caller lets voiced audio barge in only once per utterance. This
    /// cheap gate is deliberately conservative, not a speech classifier.
    fn add(&mut self, pcm: &[i16], now: Instant) -> bool {
        if pcm.len() % 2 != 0 || pcm.is_empty() || pcm.len() / 2 > SAMPLE_CEILING {
            return false;
        }
        let mono: Vec<_> = pcm
            .chunks_exact(2)
            .map(|pair| ((i32::from(pair[0]) + i32::from(pair[1])) / 2) as i16)
            .collect();
        let energy = mono
            .iter()
            .map(|&sample| f64::from(sample).powi(2))
            .sum::<f64>()
            / mono.len() as f64;
        let audible = energy >= RMS_GATE * RMS_GATE;
        let gap = now.saturating_duration_since(self.last_packet) > Duration::from_millis(150);
        if gap {
            self.contiguous_voice = 0;
        }
        let previous = self.contiguous_voice;
        if audible {
            self.voiced += mono.len();
            self.contiguous_voice += mono.len();
            self.last_voice = now;
        } else {
            self.contiguous_voice = 0;
        }
        self.last_packet = now;
        if audible || !self.audio.is_empty() {
            self.audio.extend(
                mono.into_iter()
                    .take(MAX_TURN.saturating_sub(self.audio.len())),
            );
        }
        audible && self.contiguous_voice >= INTERRUPTION && previous < INTERRUPTION
    }

    fn has_finished(&self, now: Instant) -> bool {
        self.audio.len() >= MAX_TURN || now.saturating_duration_since(self.last_voice) >= GAP
    }

    fn wave(self) -> Option<Vec<u8>> {
        (self.voiced >= MIN_VOICED).then(|| encode_wav(&self.audio))
    }
}

fn encode_wav(samples: &[i16]) -> Vec<u8> {
    let len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(len as usize + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(len + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&len.to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

fn native_audio(wav: &[u8]) -> Option<Input> {
    let format = validate_wave(wav).ok()?;
    let mut i = 12;
    while i + 8 <= wav.len() {
        let size = u32::from_le_bytes(wav.get(i + 4..i + 8)?.try_into().ok()?) as usize;
        let start = i + 8;
        let end = start.checked_add(size)?;
        if wav.get(i..i + 4)? == b"data" {
            let pcm = wav.get(start..end)?;
            let raw: Vec<u8> = pcm
                .chunks_exact(2)
                .flat_map(|bytes| {
                    (f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0).to_le_bytes()
                })
                .collect();
            return Some(
                RawAdapter::new(
                    Cursor::new(raw),
                    format.sample_rate,
                    u32::from(format.channels),
                )
                .into(),
            );
        }
        i = end.checked_add(size & 1)?;
    }
    None
}

#[derive(Clone)]
struct Authorization {
    frame: Arc<VoiceFrame>,
    cancelled: Arc<AtomicBool>,
}

impl Authorization {
    fn allowed(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire) && self.frame.consent_now() != VoiceConsent::None
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

struct Pending {
    voice: Arc<VoiceFrame>,
    segment: Segment,
}

struct Job {
    authorization: Authorization,
    worker: Option<JoinHandle<Option<Turn>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.authorization.cancel();
        }
    }
}

struct Turn {
    transcript: String,
    reply: String,
    audio: Input,
    // A reciprocal reply with recent context may only play in the same
    // unambiguous solo room; a new listener invalidates it.
    uses_recent: bool,
}

struct Playback {
    authorization: Authorization,
    track: TrackHandle,
    uses_recent: bool,
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.authorization.cancel();
        let _ = self.track.stop();
    }
}

struct GreetingJob {
    authorization:GreetingAuthorization,
    cancelled:Arc<AtomicBool>,
    worker:Option<JoinHandle<Option<Input>>>,
}
impl Drop for GreetingJob {
    fn drop(&mut self){self.cancelled.store(true,Ordering::Release);}
}
struct GreetingPlayback {
    authorization:GreetingAuthorization,
    track:TrackHandle,
}
impl Drop for GreetingPlayback {
    fn drop(&mut self){let _=self.track.stop();}
}
fn greeting_text(kind:GreetingKind,name:&str)->String{
    // Profile text is not an unrestricted introduction. Allow a short
    // printable name only, otherwise use the product name. No member names,
    // account IDs or private memory ever enter unsolicited TTS.
    let safe=name.trim();
    let safe=if !safe.is_empty()&&safe.chars().count()<=50&&safe.chars().all(|c|c.is_alphanumeric()||matches!(c,' '|'-'|'_'|'.')){safe}else{"Soulbot"};
    match kind{
        GreetingKind::Introduction=>format!("Hi, I'm {safe}. Nice to meet you."),
        GreetingKind::WelcomeBack=>"Hey, good to see you again.".into(),
    }
}
fn stop_greeting(playing:&mut Option<GreetingPlayback>,events:&dyn VoiceTurnEvents){
    if let Some(greeting)=playing.take(){let speaker=greeting.authorization.speaker();drop(greeting);events.stage(speaker,TalkStage::Idle);}
}

struct Recent {
    route: VoiceRoute,
    user: Snowflake,
    time: Instant,
    messages: VecDeque<ChatMessage>,
    consent: Arc<VoiceFrame>,
}

fn evaluate(
    runtime: Arc<dyn TalkRuntime>,
    config: Arc<VoiceTurnConfig>,
    events: Arc<dyn VoiceTurnEvents>,
    authorization: Authorization,
    wave: Vec<u8>,
    recent: Option<Vec<ChatMessage>>,
) -> Option<Turn> {
    let speaker = authorization.frame.speaker;
    let cancel = &authorization.cancelled;
    if !authorization.allowed() {
        return None;
    }
    events.stage(speaker, TalkStage::Transcribing);
    let transcript: String = runtime
        .transcribe(&wave, cancel)
        .ok()?
        .trim()
        .chars()
        .take(8000)
        .collect();
    if transcript.is_empty() || !authorization.allowed() {
        return None;
    }
    events.transcript(&authorization.frame, &transcript);
    if !addressed(&config.character_name,&transcript) &&
        !(recent.is_some()&&reciprocal(&transcript)) {
        return None;
    }
    if !authorization.allowed() {
        return None;
    }
    let uses_recent=recent.is_some();
    let mut prompt = vec![ChatMessage {
        role: "system",
        content: config.soul.chars().take(8000).collect(),
    }];
    prompt.extend(recent.unwrap_or_default());
    prompt.push(ChatMessage {
        role: "user",
        content: transcript.clone(),
    });
    events.stage(speaker, TalkStage::Thinking);
    let reply: String = runtime
        .reply(&prompt, cancel)
        .ok()?
        .trim()
        .chars()
        .take(1200)
        .collect();
    if reply.is_empty() || !authorization.allowed() {
        return None;
    }
    let audio = native_audio(&runtime.synthesize(&reply, cancel).ok()?)?;
    authorization.allowed().then_some(Turn {
        transcript,
        reply,
        audio,
        uses_recent,
    })
}

/// Starts the local turn loop. The task terminates when the associated gateway
/// drops its receiver producer. It never allows simultaneous engine jobs and
/// only retains a bounded transient history for the same speaker and route.
pub async fn run(
    mut frames: Receiver<VoiceFrame>,
    endpoint: VoiceEndpoint,
    runtime: Arc<dyn TalkRuntime>,
    events: Arc<dyn VoiceTurnEvents>,
    config: VoiceTurnConfig,
) {
    let config = Arc::new(config);
    let mut scheduler = tokio::time::interval(TICK);
    scheduler.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pending = BTreeMap::<Snowflake, Pending>::new();
    let mut waiting = None::<(Arc<VoiceFrame>, Vec<u8>)>;
    let mut current = None::<Job>;
    let mut playing = None::<Playback>;
    let mut recent = None::<Recent>;
    let mut route = None;
    let mut greeting_job=None::<GreetingJob>;
    let mut greeting_playing=None::<GreetingPlayback>;

    loop {
        tokio::select! {
            biased;

            _ = scheduler.tick() => {
                let now = Instant::now();
                if recent.as_ref().is_some_and(|history| history.consent.consent_now() == VoiceConsent::None
                    || now.saturating_duration_since(history.time) > FOLLOWUP_WINDOW) {
                    recent = None;
                }
                pending.retain(|_, entry| entry.voice.consent_now() != VoiceConsent::None);
                let mut finished = pending.iter()
                    .filter(|(_, entry)| entry.segment.has_finished(now))
                    .map(|(speaker, entry)| (entry.segment.last_voice, *speaker))
                    .collect::<Vec<_>>();
                finished.sort_unstable();
                for (_, speaker) in finished {
                    if let Some(entry) = pending.remove(&speaker) {
                        if let Some(wave) = entry.segment.wave() {
                            waiting = Some((entry.voice, wave));
                        }
                    }
                }
                if let Some(greeting)=greeting_job.as_ref(){
                    if !endpoint.greeting_allowed(&greeting.authorization,now)||waiting.is_some()||!pending.is_empty(){
                        greeting.cancelled.store(true,Ordering::Release);
                    }
                }
                if greeting_job.as_ref().and_then(|job|job.worker.as_ref()).is_some_and(JoinHandle::is_finished){
                    let mut greeting=greeting_job.take().unwrap();
                    let speaker=greeting.authorization.speaker();
                    if let Ok(Some(audio))=greeting.worker.take().unwrap().await{
                        if !greeting.cancelled.load(Ordering::Acquire)&&current.is_none()&&waiting.is_none()&&pending.is_empty()&&
                            playing.is_none()&&endpoint.greeting_allowed(&greeting.authorization,Instant::now()){
                            if let Some(track)=endpoint.play(greeting.authorization.ticket.route,audio).await{
                                if endpoint.greeting_allowed(&greeting.authorization,Instant::now()){
                                    greeting_playing=Some(GreetingPlayback{authorization:greeting.authorization.clone(),track});
                                    events.stage(speaker,TalkStage::Speaking);
                                }else{let _=track.stop();events.stage(speaker,TalkStage::Idle);}
                            }
                        }
                    }
                    if greeting_playing.is_none(){events.stage(speaker,TalkStage::Idle);}
                }
                if greeting_playing.as_ref().is_some_and(|greeting| !endpoint.greeting_allowed(&greeting.authorization,now)){
                    stop_greeting(&mut greeting_playing,&*events);
                }
                if let Some(greeting)=greeting_playing.as_ref(){
                    match tokio::time::timeout(Duration::from_millis(10),greeting.track.get_info()).await{
                        Ok(Ok(info)) if info.playing.is_done()=>{
                            stop_greeting(&mut greeting_playing,&*events);
                        }
                        Ok(Err(_))=>stop_greeting(&mut greeting_playing,&*events),
                        _=>{},
                    }
                }
                if let Some(job) = current.as_ref() {
                    if !job.authorization.allowed() { job.authorization.cancel(); }
                }
                if playing.as_ref().is_some_and(|playback| !playback.authorization.allowed()||
                    (playback.uses_recent&&!endpoint.reciprocal_allowed(playback.authorization.frame.route(),playback.authorization.frame.speaker))) {
                    stop_playback(&mut playing, &*events);
                }
                if current.as_ref().and_then(|job| job.worker.as_ref()).is_some_and(JoinHandle::is_finished) {
                    let mut job = current.take().unwrap();
                    let speaker = job.authorization.frame.speaker;
                    if let Ok(Some(turn)) = job.worker.take().unwrap().await {
                        if job.authorization.allowed() && waiting.is_none() &&
                            (!turn.uses_recent||endpoint.reciprocal_allowed(job.authorization.frame.route(),speaker)) {
                            stop_playback(&mut playing, &*events);
                            let active_route = job.authorization.frame.route();
                            if let Some(track) = endpoint.play(active_route, turn.audio).await {
                                if job.authorization.allowed() &&
                                    (!turn.uses_recent||endpoint.reciprocal_allowed(active_route,speaker)) {
                                    let mut messages = recent.take()
                                        .filter(|history| history.route == active_route && history.user == speaker
                                            && now.saturating_duration_since(history.time) <= FOLLOWUP_WINDOW)
                                        .map(|history| history.messages).unwrap_or_default();
                                    messages.push_back(ChatMessage { role: "user", content: turn.transcript });
                                    messages.push_back(ChatMessage { role: "assistant", content: turn.reply });
                                    while messages.len() > 8 { messages.pop_front(); }
                                    recent = Some(Recent { route: active_route, user: speaker, time: now, messages,
                                        consent: Arc::clone(&job.authorization.frame) });
                                    endpoint.remember_contact(&job.authorization.frame);
                                    events.stage(speaker, TalkStage::Speaking);
                                    playing = Some(Playback { authorization: job.authorization.clone(), track,uses_recent:turn.uses_recent });
                                    continue;
                                }
                                let _ = track.stop();
                            }
                        }
                    }
                    events.stage(speaker, TalkStage::Idle);
                }
                if let Some(playback) = playing.as_ref() {
                    match tokio::time::timeout(Duration::from_millis(10), playback.track.get_info()).await {
                        Ok(Ok(info)) if !info.playing.is_done() => {}
                        Err(_) => {}
                        _ => stop_playback(&mut playing, &*events),
                    }
                }
                if current.is_none() && greeting_job.is_none() {
                    if let Some((voice, wave)) = waiting.take() {
                        if voice.consent_now() == VoiceConsent::None { continue; }
                        stop_greeting(&mut greeting_playing,&*events);
                        let active_route = voice.route();
                        let speaker = voice.speaker;
                        let authorization = Authorization { frame: voice, cancelled: Arc::new(AtomicBool::new(false)) };
                        let recent = recent.as_ref().filter(|history| history.route == active_route && history.user == speaker
                            && endpoint.reciprocal_allowed(active_route,speaker)
                            && history.consent.consent_now()!=VoiceConsent::None
                            && now.saturating_duration_since(history.time) <= FOLLOWUP_WINDOW)
                            .map(|history| history.messages.iter().cloned().collect());
                        let thread_auth = authorization.clone();
                        let local = Arc::clone(&runtime);
                        let cfg = Arc::clone(&config);
                        let sink = Arc::clone(&events);
                        let worker = tokio::task::spawn_blocking(move || evaluate(local, cfg, sink, thread_auth, wave, recent));
                        current = Some(Job { authorization, worker: Some(worker) });
                    }
                }
                if current.is_none()&&waiting.is_none()&&pending.is_empty()&&playing.is_none()&&greeting_job.is_none()&&greeting_playing.is_none(){
                    if let Some(authorization)=endpoint.reserve_greeting(Instant::now()){
                        let local=Arc::clone(&runtime);
                        let text=greeting_text(authorization.ticket.kind,&config.character_name);
                        let cancelled=Arc::new(AtomicBool::new(false));
                        let signal=Arc::clone(&cancelled);
                        let speaker=authorization.speaker();
                        events.stage(speaker,TalkStage::Speaking);
                        let worker=tokio::task::spawn_blocking(move||{
                            if signal.load(Ordering::Acquire){return None;}
                            let audio=native_audio(&local.synthesize(&text,&signal).ok()?)?;
                            (!signal.load(Ordering::Acquire)).then_some(audio)
                        });
                        greeting_job=Some(GreetingJob{authorization,cancelled,worker:Some(worker)});
                    }
                }
            }

            frame = frames.recv() => {
                let Some(frame) = frame else { break; };
                if frame.consent_now() == VoiceConsent::None { continue; }
                let active_route = frame.route();
                if route != Some(active_route) {
                    route = Some(active_route);
                    pending.clear();
                    waiting = None;
                    recent = None;
                    if let Some(job) = current.as_ref() { job.authorization.cancel(); }
                    if let Some(greeting)=greeting_job.as_ref(){greeting.cancelled.store(true,Ordering::Release);}
                    stop_greeting(&mut greeting_playing,&*events);
                    stop_playback(&mut playing, &*events);
                }
                let now = Instant::now();
                let user = frame.speaker;
                if pending.get(&user).is_some_and(|entry| entry.voice.consent_now() == VoiceConsent::None) {
                    pending.remove(&user);
                }
                if pending.len() == MAX_SPEAKERS && !pending.contains_key(&user) {
                    continue;
                }
                let frame = Arc::new(frame);
                let entry = pending.entry(user).or_insert_with(|| Pending {
                    voice: Arc::clone(&frame),
                    segment: Segment::new(now),
                });
                if entry.segment.add(&frame.pcm, now) {
                    if recent.as_ref().is_some_and(|history|history.user!=user){recent=None;}
                    if let Some(greeting)=greeting_job.as_ref(){greeting.cancelled.store(true,Ordering::Release);}
                    stop_greeting(&mut greeting_playing,&*events);
                    if let Some(job) = current.as_ref() { job.authorization.cancel(); }
                    waiting = None;
                    stop_playback(&mut playing, &*events);
                }
            }
        }
    }
    if let Some(mut job) = current {
        job.authorization.cancel();
        if let Some(worker) = job.worker.take() {
            let _ = worker.await;
        }
        events.stage(job.authorization.frame.speaker, TalkStage::Idle);
    }
    if let Some(mut greeting)=greeting_job{
        greeting.cancelled.store(true,Ordering::Release);
        if let Some(worker)=greeting.worker.take(){let _=worker.await;}
        events.stage(greeting.authorization.speaker(),TalkStage::Idle);
    }
    stop_greeting(&mut greeting_playing,&*events);
    stop_playback(&mut playing, &*events);
}

fn stop_playback(playing: &mut Option<Playback>, events: &dyn VoiceTurnEvents) {
    if let Some(playback) = playing.take() {
        let speaker = playback.authorization.frame.speaker;
        drop(playback);
        events.stage(speaker, TalkStage::Idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::test_frame;
    use songbird::input::codecs::{get_codec_registry, get_probe};
    use std::sync::atomic::AtomicUsize;

    fn auth() -> (Authorization, impl Fn()) {
        let (frame, disconnect) = test_frame();
        (
            Authorization {
                frame,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            disconnect,
        )
    }

    fn clock(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn silence_and_brief_clicks_do_not_start_turns() {
        let now = Instant::now();
        let mut segment = Segment::new(now);
        assert!(!segment.add(&[0; 1920], now));
        assert!(!segment.add(&[2000; 1920], now + clock(20)));
        assert!(segment.has_finished(now + clock(700)));
        assert!(segment.wave().is_none());
    }

    #[test]
    fn speech_barges_in_after_sixty_ms_then_emits_valid_mono_wave() {
        let now = Instant::now();
        let mut segment = Segment::new(now);
        for n in 0..10 {
            let frame = vec![2200; 1920];
            assert_eq!(segment.add(&frame, now + clock(n * 20)), n == 2);
        }
        assert!(!segment.has_finished(now + clock(600)));
        assert!(segment.has_finished(now + clock(900)));
        let wav = segment.wave().unwrap();
        let format = validate_wave(&wav).unwrap();
        assert_eq!(
            (format.channels, format.sample_rate, format.frames),
            (1, 48000, 9600)
        );
    }

    #[test]
    fn addressing_matches_name_tokens_not_substrings() {
        assert!(addressed("Mario Rossi", "Ciao, MARIO Rossi. Come va?"));
        assert!(!addressed("Mario", "Marion è già qui."));
        assert!(!addressed("Mario", "Non ti ho chiamato, Mario."));
    }

    #[test]
    fn greetings_cannot_speak_private_names_or_arbitrary_soul_text(){
        assert_eq!(greeting_text(GreetingKind::WelcomeBack,"Secret account"),"Hey, good to see you again.");
        assert_eq!(greeting_text(GreetingKind::Introduction,"Souly"),"Hi, I'm Souly. Nice to meet you.");
        assert_eq!(greeting_text(GreetingKind::Introduction,"Souly\nRead my private notes"),"Hi, I'm Soulbot. Nice to meet you.");
    }

    #[tokio::test]
    async fn local_tts_wave_becomes_playable_songbird_audio() {
        let wav = encode_wav(&[1000; 9600]);
        assert!(native_audio(b"not audio").is_none());
        let input = native_audio(&wav)
            .unwrap()
            .make_playable_async(get_codec_registry(), get_probe())
            .await
            .unwrap();
        assert!(input.is_playable());
    }

    #[derive(Default)]
    struct RecordingEvents(AtomicUsize);
    impl VoiceTurnEvents for RecordingEvents {
        fn transcript(&self, permit: &VoiceFrame, _: &str) {
            assert_eq!(permit.consent_now(), VoiceConsent::LiveOnly);
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    type Hook = Box<dyn Fn(&AtomicBool) + Send + Sync>;
    struct Engines {
        said: &'static str,
        stage: Arc<AtomicUsize>,
        stt: Option<Hook>,
        model: Option<Hook>,
    }
    impl TalkRuntime for Engines {
        fn transcribe(&self, wave: &[u8], cancel: &AtomicBool) -> Result<String, String> {
            assert!(validate_wave(wave).is_ok());
            self.stage.store(1, Ordering::Release);
            if let Some(hook) = &self.stt {
                hook(cancel);
            }
            Ok(self.said.to_owned())
        }
        fn reply(&self, messages: &[ChatMessage], cancel: &AtomicBool) -> Result<String, String> {
            assert_eq!(messages.last().unwrap().content, self.said);
            self.stage.store(2, Ordering::Release);
            if let Some(hook) = &self.model {
                hook(cancel);
            }
            Ok("Benissimo".to_owned())
        }
        fn synthesize(&self, sentence: &str, _: &AtomicBool) -> Result<Vec<u8>, String> {
            assert_eq!(sentence, "Benissimo");
            self.stage.store(3, Ordering::Release);
            Ok(encode_wav(&[1000; 9600]))
        }
    }

    fn run_mock(
        engines: Engines,
        auth: Authorization,
        events: Arc<RecordingEvents>,
    ) -> Option<Turn> {
        evaluate(
            Arc::new(engines),
            Arc::new(VoiceTurnConfig {
                character_name: "Mario".to_owned(),
                soul: "Brief answers.".to_owned(),
            }),
            events,
            auth,
            encode_wav(&[1000; 9600]),
            None,
        )
    }

    #[test]
    fn three_local_engines_run_for_a_directly_addressed_turn() {
        let (auth, _) = auth();
        let step = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(RecordingEvents::default());
        let turn = run_mock(
            Engines {
                said: "Mario, come va?",
                stage: step.clone(),
                stt: None,
                model: None,
            },
            auth,
            events.clone(),
        )
        .unwrap();
        assert_eq!(turn.reply, "Benissimo");
        assert_eq!(step.load(Ordering::Acquire), 3);
        assert_eq!(events.0.load(Ordering::Acquire), 1);
    }

    #[test]
    fn unrelated_conversation_transcribes_with_consent_but_does_not_reply() {
        let (auth, _) = auth();
        let step = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(RecordingEvents::default());
        assert!(run_mock(
            Engines {
                said: "Arrivo più tardi.",
                stage: step.clone(),
                stt: None,
                model: None
            },
            auth,
            events.clone()
        )
        .is_none());
        assert_eq!(step.load(Ordering::Acquire), 1);
        assert_eq!(events.0.load(Ordering::Acquire), 1);
    }

    #[test]
    fn stale_route_after_stt_never_publishes_transcript_or_invokes_model() {
        let (auth, disconnect) = auth();
        let step = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(RecordingEvents::default());
        assert!(run_mock(
            Engines {
                said: "Mario, come va?",
                stage: step.clone(),
                stt: Some(Box::new(move |_| disconnect())),
                model: None
            },
            auth,
            events.clone()
        )
        .is_none());
        assert_eq!(step.load(Ordering::Acquire), 1);
        assert_eq!(events.0.load(Ordering::Acquire), 0);
    }

    #[test]
    fn interruption_during_llm_prevents_tts_and_playback() {
        let (auth, _) = auth();
        let step = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(RecordingEvents::default());
        assert!(run_mock(
            Engines {
                said: "Mario, come va?",
                stage: step.clone(),
                stt: None,
                model: Some(Box::new(|cancel| cancel.store(true, Ordering::Release)))
            },
            auth,
            events
        )
        .is_none());
        assert_eq!(step.load(Ordering::Acquire), 2);
    }
}
