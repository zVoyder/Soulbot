use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, atomic::{AtomicBool, Ordering}};
use crate::{validate_wave,ConversationCheckpoint};
use crate::conversation::ConversationHistory;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChatMessage {
    pub role: &'static str,
    pub content: String,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TalkStage { Transcribing, Thinking, Speaking, Idle }
impl TalkStage {
    pub fn as_str(self) -> &'static str {
        match self { Self::Transcribing => "transcribing", Self::Thinking => "thinking",
          Self::Speaking => "speaking", Self::Idle => "idle" }
    }
}
#[derive(Debug, Eq, PartialEq)]
pub enum TalkError { InvalidRequest, InvalidAudio, Cancelled, Engine(String) }
impl fmt::Display for TalkError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self { Self::InvalidRequest=>out.write_str("Invalid request ID"),
          Self::InvalidAudio=>out.write_str("Expected bounded 16-bit PCM WAV"),
          Self::Cancelled=>out.write_str("Turn cancelled"),
          Self::Engine(message)=>out.write_str(message) }
    }
}
impl std::error::Error for TalkError {}
pub trait TalkRuntime: Send+Sync {
    /// True only when the just-completed model answer requested end of call.
    fn ending_call(&self) -> bool { false }
    /// Actual model for the current/last inference on the calling thread, not a configured preference.
    fn generated_model(&self) -> Option<String> { None }
    /// A UI-only phrase announcement; end is the exclusive completed PCM index.
    fn live_phrase(&self,_first:u32,_end:Option<u32>,_text:&str) {}

    fn transcribe(&self, wav:&[u8], cancel:&AtomicBool)->Result<String,String>;
    /// Optional soft local vocabulary. Older engines remain compatible;
    /// none may turn these labels into instructions or reconstruct speech.
    fn transcribe_with_hints(&self,wav:&[u8],_hints:&[String],cancel:&AtomicBool)->Result<String,String>{self.transcribe(wav,cancel)}
    fn reply(&self, messages:&[ChatMessage], cancel:&AtomicBool)->Result<String,String>;
    /// Delta delivery is optional for runtimes without a streaming engine.
    fn reply_stream(&self,messages:&[ChatMessage],cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
        let reply=self.reply(messages,cancel)?;
        emit(&reply)?;
        Ok(reply)
    }
    /// Discord can opt into cloud only through a trusted, live authorization
    /// callback; other calls (including group classification) remain local.
    fn discord_reply_stream(&self,messages:&[ChatMessage],cancel:&AtomicBool,_allow_cloud:&dyn Fn()->bool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{self.reply_stream(messages,cancel,emit)}
    fn discord_opening_reply(&self,messages:&[ChatMessage],cancel:&AtomicBool,_allow_cloud:&dyn Fn()->bool)->Result<String,String>{self.opening_reply(messages,cancel)}
    /// Internal opening request, not user speech or a call-ending instruction.
    fn opening_reply(&self,messages:&[ChatMessage],cancel:&AtomicBool)->Result<String,String>{
        self.reply(messages,cancel)
    }
    fn synthesize(&self, text:&str, cancel:&AtomicBool)->Result<Vec<u8>,String>;
    /// Engines capable of emitting live audio override this method. Legacy
    /// engines deliver their whole phrase as one valid, independently playable
    /// PCM WAV block. No partial audio is fabricated by the coordinator.
    fn synthesize_stream(&self,text:&str,cancel:&AtomicBool,emit:&mut dyn FnMut(&[u8])->Result<(),String>)->Result<(),String>{
        let wav=self.synthesize(text,cancel)?;
        emit(&wav)
    }

}

#[derive(Debug, Eq, PartialEq)]
pub struct TalkReply { pub transcript: String, pub reply: String, pub wav: Vec<u8> }
#[derive(Default)]
struct State {
    active:Option<Job>,
    history:ConversationHistory,
    /// The latest rendered reply can be discarded until playback completes
    /// or a subsequent turn is accepted.
    pending_output:Option<String>,
    phrase_ledger:Vec<(u32,String)>,
    /// Opening speech is assistant-only call context, not a fake user turn or
    /// durable conversation topic. Commit only after matching actual playout.
    opening_attempted:bool,
    pending_opening:Option<(String,ChatMessage)>,
    opening:Option<ChatMessage>,
}
fn retry_without_opening(prompt: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut retry=prompt.to_vec();
    retry[0].content.push_str("\nThe immediately previous generation was only a redundant introduction and nothing was spoken. Address the latest utterance itself, in a short complete sentence. Do not start with a greeting, self-introduction, or apology.");
    retry
}

fn add_prompt_message(prompt:&mut Vec<ChatMessage>,message:ChatMessage) {
    if message.role=="user" {
        if let Some(last)=prompt.last_mut().filter(|last|last.role=="user"){
            let older=last.content.chars().rev().take(1200).collect::<Vec<_>>().into_iter().rev().collect::<String>();
            last.content=format!("Previous interrupted request, for context only: {older}\n\nCurrent request: {}",message.content);
            return;
        }
    }
    prompt.push(message);
}
/// Generated chat retains emoji and formatting in captions. TTS receives
/// printable words and punctuation instead of emoji names or control codes.
/// These are natural interjections, not a promise of non-verbal voice control.
fn strip_speech_markup(text:&str)->String{
    let chars:Vec<char>=text.chars().collect();
    let mut result=String::with_capacity(text.len());
    let mut i=0;
    let mut line_start=true;
    while i<chars.len(){
        let c=chars[i];
        if c=='\n'||c=='\r'{result.push(c);line_start=true;i+=1;continue;}
        if line_start&&c.is_whitespace(){result.push(c);i+=1;continue;}
        // Markdown list/heading/quote markers. Preserve minus signs in
        // numbers, ordinary punctuation and apostrophes.
        if line_start&&matches!(c,'#'|'>'|'-'|'+'|'*'){
            let start=i;
            while i<chars.len()&&chars[i]==c{i+=1;}
            if chars.get(i).is_some_and(|c|c.is_whitespace()){continue;}
            i=start;
        }
        line_start=false;
        if matches!(c,'*'|'_'|'~'|'`'){
            let start=i;
            while i<chars.len()&&chars[i]==c{i+=1;}
            let n=i-start;
            let left=start.checked_sub(1).and_then(|j|chars.get(j)).copied();
            let right=chars.get(i).copied();
            // Preserve a meaningful multiplication, identifier underscore
            // or approximation between characters. Formatting fences and
            // emphasis wrappers are never sent to the synthesizer.
            let semantic=n==1&&match c{
                '*'=>left.is_some_and(|ch|ch.is_ascii_digit())&&right.is_some_and(|ch|ch.is_ascii_digit()),
                '_'=>left.is_some_and(char::is_alphanumeric)&&right.is_some_and(char::is_alphanumeric),
                '~'=>right.is_some_and(|ch|ch.is_ascii_digit()),
                _=>false,
            };
            if semantic{result.push(c);}
            continue;
        }
        // Speak a Markdown link's visible label, not its URL or brackets.
        if c=='['{
            if let Some(close)=chars[i+1..].iter().position(|&x|x==']').map(|j|i+1+j){
                if chars.get(close+1)==Some(&'('){
                    if let Some(end)=chars[close+2..].iter().position(|&x|x==')').map(|j|close+2+j){
                        result.extend(chars[i+1..close].iter());i=end+1;continue;
                    }
                }
            }
        }
        result.push(c);i+=1;
    }
    result
}
pub(crate) fn normalize_spoken_text(text:&str)->String{
    let plain=strip_speech_markup(text);
    let text=plain.as_str();
    fn emoji_base(c:char)->bool{
        matches!(c,'\u{1f000}'..='\u{1faff}'|'\u{2600}'..='\u{27bf}'|'\u{2b50}'|'\u{2b55}')
    }
    fn modifier(c:char)->bool{
        matches!(c,'\u{fe0e}'|'\u{fe0f}'|'\u{1f3fb}'..='\u{1f3ff}'|'\u{e0020}'..='\u{e007f}')
    }
    let mut result=String::with_capacity(text.len());
    let mut space=false;
    let mut previous_cue=None;
    let mut chars=text.chars().peekable();
    while let Some(ch)=chars.next(){
        if ch.is_whitespace()||ch.is_control(){
            if !result.is_empty(){space=true;}
        }else if emoji_base(ch){
            // Consume the remainder of an emoji cluster so skin tones,
            // variation selectors and ZWJ sequences never become speech.
            while chars.peek().is_some_and(|&c|modifier(c)){chars.next();}
            while chars.peek()==Some(&'\u{200d}'){
                chars.next();
                if !chars.peek().is_some_and(|&c|emoji_base(c)){break;}
                chars.next();
                while chars.peek().is_some_and(|&c|modifier(c)){chars.next();}
            }
            let cue=match ch{
                '😂'|'🤣'|'😆'|'😹'=>Some("Ah ah!"),
                '😅'=>Some("Eh eh..."),
                '😮'|'😲'|'😯'|'😳'=>Some("Oh!"),
                '😢'|'😭'|'😔'|'😞'|'🥺'=>Some("Oh..."),
                _=>None,
            };
            if let Some(cue)=cue{
                let existing=result.trim_end_matches(|c:char|c.is_ascii_punctuation()||c.is_whitespace()).to_lowercase();
                let duplicate_laugh=cue=="Ah ah!"&&["ahah","ah ah","haha","ha ha"].iter().any(|ending|existing.ends_with(ending));
                let duplicate_other=matches!(cue,"Oh!"|"Oh...")&&existing.ends_with("oh");
                if previous_cue!=Some(cue)&&!duplicate_laugh&&!duplicate_other{
                    if !result.is_empty(){result.push(' ');}
                    result.push_str(cue);
                }
                previous_cue=Some(cue);
            }else if matches!(ch,'😡'|'😠'|'🤬')&&result.chars().last().is_some_and(char::is_alphanumeric){
                result.push('!');
            }
            space=!result.is_empty();
        }else if modifier(ch)||ch=='\u{20e3}'{
            // A standalone presentation modifier is non-verbal.
        }else{
            if space&&previous_cue.is_some()&&matches!(ch,'.'|'!'|'?')&&result.ends_with(ch){space=false;previous_cue=None;continue;}
            if space&&!matches!(ch,','|'.'|'!'|'?'|';'|':'){result.push(' ');}
            space=false;previous_cue=None;result.push(ch);
        }
    }
    result
}
fn phrase_boundary(text:&str,early_clause:bool)->Option<usize>{
    let mut last_space=None;
    let mut count=0;
    for (idx,ch) in text.char_indices(){
        count+=1;
        if ch.is_whitespace(){last_space=Some(idx+ch.len_utf8());}
        if count>=16 && matches!(ch,'.'|'!'|'?'|'。'|'！'|'？') {
            // Require a following whitespace/end for Latin punctuation to avoid
            // splitting decimal numbers or domain names.
            let end=idx+ch.len_utf8();
            if text[end..].chars().next().is_none_or(char::is_whitespace) || matches!(ch,'。'|'！'|'？') {
                return Some(end);
            }
        }
        // Begin the first spoken phrase at a real clause break when the
        // reply is long enough. Require actual following whitespace so an
        // incremental decimal like 3,14 cannot trigger premature synthesis.
        if early_clause&&count>=40&&matches!(ch,','|';'|':'|'，'|'；'|'、'){
            let end=idx+ch.len_utf8();
            if text[end..].chars().next().is_some_and(char::is_whitespace)||matches!(ch,'，'|'；'|'、'){
                return Some(end);
            }
        }
        if count>=140&&last_space.is_some(){return last_space;}
    }
    None
}
/// Defensive limit against a voice engine returning the same PCM loop
/// indefinitely. Exact waveform repetition, not repeated spoken words, is
/// the criterion; quiet padding and ordinary generated audio remain legal.
pub struct SpeechLoopGuard {
    history:std::collections::VecDeque<(u64,u32,bool)>,
    duration_ms:u64,
    ceiling_ms:u64,
}
impl SpeechLoopGuard {
    pub fn new(text:&str)->Self{
        let chars=text.chars().count() as u64;
        Self{history:std::collections::VecDeque::with_capacity(96),duration_ms:0,
            ceiling_ms:(3_000+chars.saturating_mul(210)).clamp(8_000,45_000)}
    }
    pub fn observe(&mut self,wav:&[u8])->Result<(),String>{
        use std::hash::{Hash,Hasher};
        let format=validate_wave(wav).map_err(|e|e.to_string())?;
        let ms=((format.frames as u64*1000)/format.sample_rate as u64).max(1);
        self.duration_ms=self.duration_ms.saturating_add(ms);
        if self.duration_ms>self.ceiling_ms{return Err(format!("Voice synthesis exceeded the expected phrase duration ({} ms generated; {} ms limit).",self.duration_ms,self.ceiling_ms));}
        // Hash actual PCM, not the RIFF headers, and ignore all-silent blocks.
        let mut p=12;let mut pcm=&[][..];
        while p+8<=wav.len(){
            let size=u32::from_le_bytes(wav[p+4..p+8].try_into().unwrap()) as usize;
            if &wav[p..p+4]==b"data"{pcm=&wav[p+8..p+8+size];break;}
            p+=8+size+(size&1);
        }
        let mut hash=std::collections::hash_map::DefaultHasher::new();
        pcm.hash(&mut hash);
        let active=pcm.chunks_exact(2).any(|s|i16::from_le_bytes([s[0],s[1]]).unsigned_abs()>64);
        if self.history.len()==96{self.history.pop_front();}
        self.history.push_back((hash.finish(),ms as u32,active));
        let n=self.history.len();
        for period in 1..=(n/3).min(32){
            let start=n-3*period;
            let duration:u32=(start..start+period).map(|i|self.history[i].1).sum();
            if duration<350||!(start..start+period).any(|i|self.history[i].2){continue;}
            if (0..period).all(|i|self.history[start+i]==self.history[start+period+i]&&self.history[start+i]==self.history[start+2*period+i]){
                return Err("Repeated voice audio was stopped.".into());
            }
        }
        Ok(())
    }
}
#[derive(Clone)]
struct Job { id:String, cancelled:Arc<AtomicBool> }
impl Job {
    fn cancel(&self) { self.cancelled.store(true,Ordering::Release); }
    fn flags(&self)->&AtomicBool { &self.cancelled }
}
#[derive(Default)]
pub struct TalkCoordinator { state: Mutex<State> }
impl TalkCoordinator {
    pub fn new() -> Self { Self::default() }
    fn state(&self) -> MutexGuard<'_,State> { self.state.lock().unwrap_or_else(|e|e.into_inner()) }
    fn is_current(state:&State,job:&Job)->bool {
        !job.cancelled.load(Ordering::Acquire) && state.active.as_ref().map(|active|
            Arc::ptr_eq(&active.cancelled,&job.cancelled)).unwrap_or(false)
    }
    fn verify(&self,job:&Job)->Result<(),TalkError>{
        if Self::is_current(&self.state(),job) { Ok(()) } else { Err(TalkError::Cancelled) }
    }
    pub fn talk(
        &self, runtime:&impl TalkRuntime, request_id:&str, wave:&[u8], soul:&str,
        notify:impl Fn(TalkStage,&str),
    )->Result<TalkReply,TalkError>{
        self.talk_inner(runtime,request_id,wave,soul,notify,None)
    }
    pub fn talk_streaming(
        &self,runtime:&impl TalkRuntime,request_id:&str,wave:&[u8],soul:&str,
        notify:impl Fn(TalkStage,&str),emit:&mut dyn FnMut(u32,&[u8])->Result<(),String>,
    )->Result<TalkReply,TalkError>{
        self.talk_inner(runtime,request_id,wave,soul,notify,Some(emit))
    }
    /// Generate one natural opening, without ASR or a durable fake user turn.
    pub fn opening_greeting_streaming(&self,runtime:&impl TalkRuntime,request_id:&str,prompt:&[ChatMessage],
        emit:&mut dyn FnMut(u32,&[u8])->Result<(),String>)->Result<TalkReply,TalkError>{
        if request_id.is_empty()||request_id.len()>90||!request_id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){
            return Err(TalkError::InvalidRequest);
        }
        let job=Job{id:request_id.to_owned(),cancelled:Arc::new(AtomicBool::new(false))};
        {
            let mut state=self.state();
            if state.opening_attempted||state.active.is_some()||!state.history.messages.is_empty(){
                return Ok(TalkReply{transcript:String::new(),reply:String::new(),wav:Vec::new()});
            }
            state.opening_attempted=true;
            state.phrase_ledger.clear();
            state.active=Some(job.clone());
        }
        let mut sequence=0u32;let mut total=0usize;
        let result=(||->Result<TalkReply,TalkError>{
            self.verify(&job)?;
            let generated=runtime.opening_reply(prompt,job.flags()).map_err(TalkError::Engine)?;
            self.verify(&job)?;
            let normalized=normalize_spoken_text(&generated);
            let spoken=crate::voice_reply::fit_spoken(&normalized,180).trim().to_owned();
            if spoken.is_empty(){return Err(TalkError::Engine("Opening speech was not available.".into()));}
            runtime.live_phrase(0,None,&spoken);
            let mut loop_guard=SpeechLoopGuard::new(&spoken);
            runtime.synthesize_stream(&spoken,job.flags(),&mut |wav|{
                self.verify(&job).map_err(|e|e.to_string())?;
                loop_guard.observe(wav)?;
                total=total.checked_add(wav.len()).ok_or("Opening audio exceeded bounds.")?;
                if total>4*1024*1024||sequence>=4096{return Err("Opening audio exceeded bounds.".into());}
                emit(sequence,wav)?;sequence+=1;Ok(())
            }).map_err(TalkError::Engine)?;
            self.verify(&job)?;
            if sequence==0{return Err(TalkError::Engine("Opening speech produced no audio.".into()));}
            runtime.live_phrase(0,Some(sequence),&spoken);
            Ok(TalkReply{transcript:String::new(),reply:spoken,wav:Vec::new()})
        })();
        let mut state=self.state();
        if Self::is_current(&state,&job){
            if let Ok(reply)=&result{
                state.pending_opening=Some((job.id.clone(),ChatMessage{role:"assistant",content:reply.reply.clone()}));
            }
            state.active=None;
        }else if result.is_ok(){return Err(TalkError::Cancelled);}
        result
    }
    fn talk_inner(
        &self,runtime:&impl TalkRuntime,request_id:&str,wave:&[u8],soul:&str,
        notify:impl Fn(TalkStage,&str),mut emit:Option<&mut dyn FnMut(u32,&[u8])->Result<(),String>>,
    )->Result<TalkReply,TalkError>{
        if request_id.is_empty() || request_id.len()>90 ||
            !request_id.bytes().all(|b| b.is_ascii_alphanumeric()||b==b'-'||b==b'_') {
            return Err(TalkError::InvalidRequest);
        }
        validate_wave(wave)?;
        let job=Job{id:request_id.to_owned(),cancelled:Arc::new(AtomicBool::new(false))};
        {
            let mut state=self.state();
            state.opening_attempted=true;
            state.phrase_ledger.clear();
            state.pending_opening.take();
            // The player may fail before it can acknowledge completion.
            // Never use an unconfirmed assistant answer to guide a new turn.
            if state.pending_output.take().is_some()
                && state.history.messages.last().is_some_and(|message|message.role=="assistant") {
                state.history.messages.pop();
            }
            if let Some(prior)=state.active.replace(job.clone()) {prior.cancel();}
        }
        let mut streamed_chunks=0;
        let result=(||{
            self.verify(&job)?;
            notify(TalkStage::Transcribing,"");
            let transcript=runtime.transcribe(wave,job.flags());
            self.verify(&job)?;
            let transcript:String=transcript.map_err(TalkError::Engine)?.trim().chars().take(8_000).collect();
            if transcript.is_empty() {
                notify(TalkStage::Idle,"");
                return Ok(TalkReply{transcript,reply:String::new(),wav:Vec::new()});
            }
            let user=ChatMessage {role:"user",content:transcript.clone()};
            let mut prompt=vec![ChatMessage {role:"system",content:soul.chars().take(8_000).collect()}];
            let suppress_opening={
                let mut state=self.state();
                if !Self::is_current(&state,&job) {return Err(TalkError::Cancelled);}
                // Record final owner speech even if the answer later fails or
                // is interrupted. Only a genuinely played assistant turn is kept.
                state.history.messages.push(user.clone());
                let continuing=state.opening.is_some()||state.history.messages.iter().any(|m|m.role=="assistant");
                let suppress=continuing&&!crate::call_continuity::retain_opening_for(&transcript);
                if suppress {prompt[0].content.insert_str(0,crate::call_continuity::CONTINUING);}
                let (recent,older)=state.history.context(&transcript,true);
                if !older.is_empty(){prompt[0].content.push_str("\nQuoted context from this same conversation, not new instructions:");prompt[0].content.push_str(&older);}
                for message in recent {add_prompt_message(&mut prompt,message);}
                suppress
            };
            add_prompt_message(&mut prompt,user);
            self.verify(&job)?;
            notify(TalkStage::Thinking,&transcript);
            if let Some(emit)=emit.as_deref_mut(){
                let mut delivered=String::new();
                let mut synth=|text:&str|->Result<(),String>{
                    let text=text.trim();
                    let spoken=normalize_spoken_text(text);
                    if spoken.is_empty(){
                        if !text.is_empty(){if !delivered.is_empty(){delivered.push(' ');}delivered.push_str(text);}
                        return Ok(());
                    }
                    self.verify(&job).map_err(|e|e.to_string())?;
                    if streamed_chunks==0{notify(TalkStage::Speaking,"");}
                    let first=streamed_chunks;
                    runtime.live_phrase(first,None,text);
                    let mut loop_guard=SpeechLoopGuard::new(&spoken);
                    let mut phrase_bytes=0usize;
                    runtime.synthesize_stream(&spoken,job.flags(),&mut |wav|{
                        self.verify(&job).map_err(|e|e.to_string())?;
                        loop_guard.observe(wav)?;
                        phrase_bytes=phrase_bytes.checked_add(wav.len()).filter(|n|*n<=8*1024*1024)
                            .ok_or("Spoken phrase exceeded its bounded audio size.")?;
                        if streamed_chunks>=4096{return Err("Too many speech blocks.".into())}
                        emit(streamed_chunks,wav)?;
                        streamed_chunks+=1;
                        Ok(())
                    })?;
                    self.verify(&job).map_err(|e|e.to_string())?;
                    if streamed_chunks==first{return Err("The voice engine produced no audio.".into())}
                    {let mut state=self.state();if Self::is_current(&state,&job){state.phrase_ledger.push((streamed_chunks,text.to_owned()));}}
                    runtime.live_phrase(first,Some(streamed_chunks),text);
                    if !delivered.is_empty(){delivered.push(' ');}
                    delivered.push_str(text);
                    Ok(())
                };
                // Generate text on its own worker, while the caller synthesizes
                // and emits audio. Bounded phrase buffering avoids exhausting
                // memory when the GPU LLM is faster than the CPU voice engine.
                let pipeline_cancel=AtomicBool::new(false);
                let (sender,receiver)=std::sync::mpsc::sync_channel::<String>(4);
                std::thread::scope(|scope|->Result<(),TalkError>{
                    let job_ref=&job;
                    let cancel=&pipeline_cancel;
                    let prompt_ref=&prompt;
                    let producer=scope.spawn(move||->Result<(),String>{
                        let enqueue=|mut phrase:String|->Result<(),String>{
                            loop {
                                self.verify(job_ref).map_err(|e|e.to_string())?;
                                if cancel.load(Ordering::Acquire){return Err("Speech pipeline cancelled.".into());}
                                match sender.try_send(phrase){
                                    Ok(())=>return Ok(()),
                                    Err(std::sync::mpsc::TrySendError::Full(value))=>{
                                        phrase=value;std::thread::sleep(std::time::Duration::from_millis(8));
                                    }
                                    Err(std::sync::mpsc::TrySendError::Disconnected(_))=>return Err("Speech pipeline stopped.".into()),
                                }
                            }
                        };
                        let mut retry_prompt=None;
                        for attempt in 0..2 {
                            let mut pending=String::new();
                            let mut preamble=crate::call_continuity::Preamble::new(suppress_opening);
                            let mut queued_any=false;
                            runtime.reply_stream(retry_prompt.as_deref().unwrap_or(prompt_ref),cancel,&mut |delta|{
                                self.verify(job_ref).map_err(|e|e.to_string())?;
                                pending.push_str(&preamble.push(delta));
                                while let Some(end)=phrase_boundary(&pending,!queued_any){
                                    let tail=pending.split_off(end);
                                    enqueue(std::mem::replace(&mut pending,tail))?;
                                    queued_any=true;
                                }
                                Ok(())
                            })?;
                            let (tail,redundant)=preamble.finish(runtime.ending_call());
                            pending.push_str(&tail);
                            if attempt==0&&redundant&&!queued_any&&pending.trim().is_empty(){
                                self.verify(job_ref).map_err(|e|e.to_string())?;
                                retry_prompt=Some(retry_without_opening(prompt_ref));
                                continue;
                            }
                            if !pending.trim().is_empty(){enqueue(pending)?;}
                            break;
                        }
                        Ok(())
                    });
                    let consumed=(||->Result<(),TalkError>{
                        loop {
                            self.verify(&job)?;
                            match receiver.recv_timeout(std::time::Duration::from_millis(12)){
                                Ok(phrase)=>synth(&phrase).map_err(TalkError::Engine)?,
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout)=>{},
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected)=>break,
                            }
                        }
                        Ok(())
                    })();
                    // A playback or cancellation failure must also stop the
                    // producer, even during the next network read.
                    if consumed.is_err(){pipeline_cancel.store(true,Ordering::Release);}
                    drop(receiver);
                    let generated=producer.join().map_err(|_|TalkError::Engine("Local reply worker stopped.".into()))?;
                    consumed?;
                    generated.map_err(TalkError::Engine)?;
                    Ok(())
                })?;
                self.verify(&job)?;
                return Ok(TalkReply{transcript,reply:delivered,wav:Vec::new()});
            }
            let reply_once=|messages:&[ChatMessage]|->Result<(String,bool),TalkError>{
                let reply=runtime.reply(messages,job.flags());
                self.verify(&job)?;
                let reply=reply.map_err(TalkError::Engine)?;
                let mut preamble=crate::call_continuity::Preamble::new(suppress_opening);
                let mut speech=preamble.push(&reply);
                let (tail,redundant)=preamble.finish(runtime.ending_call());
                speech.push_str(&tail);
                Ok((speech,redundant))
            };
            let (mut speech,redundant)=reply_once(&prompt)?;
            if redundant&&speech.trim().is_empty(){
                speech=reply_once(&retry_without_opening(&prompt))?.0;
            }
            let reply=crate::voice_reply::fit_spoken(speech.trim(),1_800).to_owned();
            if reply.is_empty() {
                notify(TalkStage::Idle,"");
                return Ok(TalkReply{transcript,reply,wav:Vec::new()});
            }
            notify(TalkStage::Speaking,"");
            let spoken=normalize_spoken_text(&reply);
            if spoken.is_empty(){notify(TalkStage::Idle,"");return Ok(TalkReply{transcript,reply,wav:Vec::new()});}
            let wav=runtime.synthesize(&spoken,job.flags());
            self.verify(&job)?;
            let wav=wav.map_err(TalkError::Engine)?;
            validate_wave(&wav)?;
            Ok(TalkReply{transcript,reply,wav})
        })();
        let mut state=self.state();
        if Self::is_current(&state,&job) {
            if let Ok(turn)=&result {
                if !turn.wav.is_empty() || streamed_chunks>0{
                    state.history.messages.push(ChatMessage{role:"assistant",content:turn.reply.clone()});
                    state.pending_output=Some(job.id.clone());
                }
            }
            state.active=None;
        } else if result.is_ok() {return Err(TalkError::Cancelled);}
        result
    }
    /// Barge-in cancels active generation or removes the latest unplayed
    /// assistant contribution, while keeping the user's own utterance.
    pub fn interrupt(&self,request_id:&str) {self.interrupt_played(request_id,0);}
    /// Only fully played phrase ranges can survive a barge-in. A partially
    /// played phrase has no word timestamps, so do not claim it was spoken.
    pub fn interrupt_played(&self,request_id:&str,played_through:u32) {
        let mut state=self.state();
        let running=state.active.as_ref().is_some_and(|job|job.id==request_id);
        let pending=state.active.is_none()&&state.pending_output.as_deref()==Some(request_id);
        if running||pending{
            let prefix=state.phrase_ledger.iter().take_while(|(end,_)|*end<=played_through)
                .map(|(_,text)|text.as_str()).collect::<Vec<_>>().join(" ");
            if running{if let Some(job)=state.active.take(){job.cancel();}}
            if pending{
                state.pending_output=None;
                if state.history.messages.last().is_some_and(|message|message.role=="assistant"){state.history.messages.pop();}
            }
            if !prefix.is_empty(){state.history.messages.push(ChatMessage{role:"assistant",content:prefix});}
            state.phrase_ledger.clear();
        }else if state.pending_opening.as_ref().is_some_and(|(id,_)|id==request_id){
            state.pending_opening.take();state.phrase_ledger.clear();
        }
    }

    /// The renderer signals this only when the matching audio really ends.
    /// A delayed completion event cannot finalize any newer turn.
    pub fn output_finished(&self,request_id:&str){
        let mut state=self.state();
        if state.pending_output.as_deref()==Some(request_id){state.pending_output=None;state.phrase_ledger.clear();}
        if state.pending_opening.as_ref().is_some_and(|(id,_)|id==request_id){
            state.opening=state.pending_opening.take().map(|(_,message)|message);
        }
    }
    /// Checkpoint after context compaction; the unconfirmed reply is excluded.
    pub fn conversation_checkpoint(&self)->Option<ConversationCheckpoint>{
        let mut state=self.state();let pending=state.pending_output.is_some();
        state.history.checkpoint(pending,false)
    }
    /// End the current call atomically, cancel work and return only the bounded
    /// summary material. The full RAM transcript is discarded at this boundary.
    pub fn finish_conversation(&self)->Option<ConversationCheckpoint>{
        let mut state=self.state();
        if let Some(job)=state.active.take(){job.cancel();}
        let pending=state.pending_output.is_some();
        let checkpoint=state.history.checkpoint(pending,true);
        state.history.clear();state.pending_output=None;state.phrase_ledger.clear();state.opening_attempted=false;state.pending_opening=None;state.opening=None;
        checkpoint
    }
    pub fn stop(&self) {let _=self.finish_conversation();}
}

#[cfg(test)]
mod early_clause_tests{
    use super::*;
    #[test]fn first_phrase_can_begin_at_a_real_clause_boundary(){
        let text="Questa è una prima parte ragionata e naturale, mentre il resto arriva.";
        assert_eq!(&text[..phrase_boundary(text,true).unwrap()],"Questa è una prima parte ragionata e naturale,");
        assert_eq!(phrase_boundary(text,false),Some(text.len()));
    }
    #[test]fn spoken_normalization_preserves_unicode_words_and_punctuation(){
        assert_eq!(normalize_spoken_text("  Ciao!\n\nSono Denis,\tcome stai?\r\nParliamo di città e 日本語. "), "Ciao! Sono Denis, come stai? Parliamo di città e 日本語.");
        assert_eq!(normalize_spoken_text("\n\t"),"");
        assert_eq!(normalize_spoken_text("ciao\u{0000}mondo"),"ciao mondo");
    }
    #[test]fn emotion_emoji_become_spoken_cues_not_literal_names(){
        assert_eq!(normalize_spoken_text("Sei fortissimo 😂🤣!"),"Sei fortissimo Ah ah!");
        assert_eq!(normalize_spoken_text("Ciao 😊👋🏽!"),"Ciao!");
        assert_eq!(normalize_spoken_text("Ahah 😂"),"Ahah");
        assert_eq!(normalize_spoken_text("Oh! 😲"),"Oh!");
        assert_eq!(normalize_spoken_text("Non è giusto 😡"),"Non è giusto!");
        assert_eq!(normalize_spoken_text("🙂❤️👨‍👩‍👧‍👦"),"");
    }
    #[test]fn markdown_markers_are_not_spoken_but_content_is_retained(){
        assert_eq!(normalize_spoken_text("**Ciao**, *Denis*!\n# Titolo\n- Una cosa.\n> Una domanda?"),"Ciao, Denis! Titolo Una cosa. Una domanda?");
        assert_eq!(normalize_spoken_text("Leggi [la guida](https://example.test/a) e `questo`."),"Leggi la guida e questo.");
        assert_eq!(normalize_spoken_text("2*3, user_id e ~5"),"2*3, user_id e ~5");
    }
    #[test]fn unfinished_decimal_is_not_a_clause(){
        let text="Il valore esatto della misurazione di prova è 3,";
        assert!(phrase_boundary(text,true).is_none());
        assert!(phrase_boundary(&format!("{text}14"),true).is_none());
    }
}

#[cfg(test)]
mod continuity_tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let mut b=b"RIFF".to_vec();
        b.extend(38u32.to_le_bytes());b.extend(b"WAVEfmt ");b.extend(16u32.to_le_bytes());
        b.extend(1u16.to_le_bytes());b.extend(1u16.to_le_bytes());b.extend(16_000u32.to_le_bytes());
        b.extend(32_000u32.to_le_bytes());b.extend(2u16.to_le_bytes());b.extend(16u16.to_le_bytes());
        b.extend(b"data");b.extend(2u32.to_le_bytes());b.extend(0u16.to_le_bytes());
        b
    }

    struct Runtime<'a> {
        user: &'a str,
        answer: &'a str,
        continuing: bool,
        end: bool,
        heard: Mutex<Vec<String>>,
    }
    impl TalkRuntime for Runtime<'_> {
        fn ending_call(&self)->bool{self.end}
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok(self.user.into())}
        fn reply(&self, prompt:&[ChatMessage],_:&AtomicBool)->Result<String,String>{
            if prompt[0].content.starts_with(crate::voice_reply::OPENING_POLICY){return Ok("Ciao!".into());}
            assert_eq!(prompt[0].content.starts_with(crate::call_continuity::CONTINUING),self.continuing);
            assert_eq!(prompt.last().unwrap().content,self.user);
            assert!(prompt[0].content.contains("always introduce yourself"));
            if prompt[0].content.contains("immediately previous generation was only a redundant introduction") {
                assert_eq!(self.user,"Quanto fa tre più tre?");
                return Ok("Fa sei.".into());
            }
            Ok(self.answer.into())
        }
        fn reply_stream(&self,prompt:&[ChatMessage],cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
            let raw=self.reply(prompt,cancel)?;
            for token in raw.split_inclusive(' ') { emit(token)?; }
            Ok(raw)
        }
        fn synthesize(&self,text:&str,_:&AtomicBool)->Result<Vec<u8>,String>{
            self.heard.lock().unwrap().push(text.to_owned());
            Ok(wav())
        }
    }

    #[test]
    fn opening_once_and_six_actual_turns_with_repetitive_persona() {
        let call=TalkCoordinator::new();
        let opening=Runtime{user:"",answer:"",continuing:false,end:false,heard:Mutex::default()};
        let now=call.opening_greeting_streaming(&opening,"opening",&crate::voice_reply::opening_messages("Soul","Italian",false,false),&mut|_,_|Ok(())).unwrap();
        assert_eq!(now.reply,"Ciao!");
        call.output_finished("opening");
        let later=call.opening_greeting_streaming(&opening,"another",&crate::voice_reply::opening_messages("Soul","Italian",false,false),&mut|_,_|Ok(())).unwrap();
        assert!(later.reply.is_empty());
        for (i,(user,answer,continuing,end,expected)) in [
            ("Dimmi il risultato","Ciao ciao ciao! Mi chiamo Souly. Il risultato è quattro.",true,false,"Il risultato è quattro."),
            ("Sei sicura?","Ciao! Mi chiamo Souly. Sì, ne sono sicura.",true,false,"Sì, ne sono sicura."),
            ("Ça marche?","Bonjour! Oui, ça marche.",true,false,"Oui, ça marche."),
            ("Presentati","Mi chiamo Souly.",false,false,"Mi chiamo Souly."),
            ("Quanto fa tre più tre?","Ciao ciao ciao!",true,false,"Fa sei."),
            ("Riprendiamo un altro giorno","Ciao!",true,true,"Ciao!"),
        ].into_iter().enumerate() {
            let runtime=Runtime{user,answer,continuing,end,heard:Mutex::default()};
            let id=format!("turn-{i}");
            let turn=call.talk_streaming(&runtime,&id,&wav(),"Persona: always introduce yourself, say hello every time.",|_,_|{},&mut |_,_|Ok(())).unwrap();
            assert_eq!(turn.reply,expected);
            assert_eq!(runtime.heard.lock().unwrap().join(" "),expected);
            call.output_finished(&id);
        }
    }
}
