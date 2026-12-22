use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, atomic::{AtomicBool, Ordering}};
use crate::validate_wave;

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
    fn transcribe(&self, wav:&[u8], cancel:&AtomicBool)->Result<String,String>;
    fn reply(&self, messages:&[ChatMessage], cancel:&AtomicBool)->Result<String,String>;
    /// Delta delivery is optional for runtimes without a streaming engine.
    fn reply_stream(&self,messages:&[ChatMessage],cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
        let reply=self.reply(messages,cancel)?;
        emit(&reply)?;
        Ok(reply)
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
    history:Vec<ChatMessage>,
    /// The latest rendered reply can be discarded until playback completes
    /// or a subsequent turn is accepted.
    pending_output:Option<String>,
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
/// Generated chat can contain paragraph breaks, tabs or non-printing
/// controls. Speech engines accept a single printable text fragment. Keep
/// semantic words and punctuation intact, replacing separators with one space.
pub(crate) fn normalize_spoken_text(text:&str)->String{
    let mut result=String::with_capacity(text.len());
    let mut space=false;
    for ch in text.chars(){
        if ch.is_whitespace()||ch.is_control(){
            if !result.is_empty(){space=true;}
        }else{
            if space{result.push(' ');space=false;}
            result.push(ch);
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
        if count>=140{return last_space.or(Some(idx+ch.len_utf8()));}
    }
    None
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
            // The player may fail before it can acknowledge completion.
            // Never use an unconfirmed assistant answer to guide a new turn.
            if state.pending_output.take().is_some()
                && state.history.last().is_some_and(|message|message.role=="assistant") {
                state.history.pop();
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
            {
                let state=self.state();
                if !Self::is_current(&state,&job) {return Err(TalkError::Cancelled);}
                for message in state.history.iter().cloned() {add_prompt_message(&mut prompt,message);}
            }
            add_prompt_message(&mut prompt,user);
            self.verify(&job)?;
            notify(TalkStage::Thinking,&transcript);
            if let Some(emit)=emit.as_deref_mut(){
                let mut delivered=String::new();
                let mut synth=|text:&str|->Result<(),String>{
                    let text=text.trim();
                    let spoken=normalize_spoken_text(text);
                    if spoken.is_empty(){return Ok(());}
                    self.verify(&job).map_err(|e|e.to_string())?;
                    if streamed_chunks==0{notify(TalkStage::Speaking,"");}
                    let first=streamed_chunks;
                    let mut phrase_bytes=0usize;
                    runtime.synthesize_stream(&spoken,job.flags(),&mut |wav|{
                        self.verify(&job).map_err(|e|e.to_string())?;
                        validate_wave(wav).map_err(|e|e.to_string())?;
                        phrase_bytes=phrase_bytes.checked_add(wav.len()).filter(|n|*n<=8*1024*1024)
                            .ok_or("Spoken phrase exceeded its bounded audio size.")?;
                        if streamed_chunks>=4096{return Err("Too many speech blocks.".into())}
                        emit(streamed_chunks,wav)?;
                        streamed_chunks+=1;
                        Ok(())
                    })?;
                    self.verify(&job).map_err(|e|e.to_string())?;
                    if streamed_chunks==first{return Err("The voice engine produced no audio.".into())}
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
                        let mut pending=String::new();
                        let mut queued_any=false;
                        runtime.reply_stream(prompt_ref,cancel,&mut |delta|{
                            self.verify(job_ref).map_err(|e|e.to_string())?;
                            pending.push_str(delta);
                            while let Some(end)=phrase_boundary(&pending,!queued_any){
                                let tail=pending.split_off(end);
                                enqueue(std::mem::replace(&mut pending,tail))?;
                                queued_any=true;
                            }
                            Ok(())
                        })?;
                        if !pending.trim().is_empty(){enqueue(pending)?;}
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
            let reply=runtime.reply(&prompt,job.flags());
            self.verify(&job)?;
            let reply:String=reply.map_err(TalkError::Engine)?.trim().chars().take(1_800).collect();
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
                    state.history.push(ChatMessage{role:"user",content:turn.transcript.clone()});
                    state.history.push(ChatMessage{role:"assistant",content:turn.reply.clone()});
                    state.pending_output=Some(job.id.clone());
                    let excess=state.history.len().saturating_sub(8);
                    state.history.drain(..excess);
                }
            }
            state.active=None;
        } else if result.is_ok() {return Err(TalkError::Cancelled);}
        result
    }
    /// Barge-in cancels active generation or removes the latest unplayed
    /// assistant contribution, while keeping the user's own utterance.
    pub fn interrupt(&self,request_id:&str) {
        let mut state=self.state();
        if state.active.as_ref().is_some_and(|job|job.id==request_id){
            if let Some(job)=state.active.take(){job.cancel();}
        } else if state.active.is_none() && state.pending_output.as_deref()==Some(request_id) {
            state.pending_output=None;
            if state.history.last().is_some_and(|message|message.role=="assistant"){state.history.pop();}
        }
    }

    /// The renderer signals this only when the matching audio really ends.
    /// A delayed completion event cannot finalize any newer turn.
    pub fn output_finished(&self,request_id:&str){
        let mut state=self.state();
        if state.pending_output.as_deref()==Some(request_id){state.pending_output=None;}
    }
    /// End the current local conversation, cancel work and forget transient turns.
    pub fn stop(&self) {
        let mut state=self.state();
        if let Some(job)=state.active.take(){job.cancel();}
        state.history.clear();
        state.pending_output=None;
    }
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
    #[test]fn unfinished_decimal_is_not_a_clause(){
        let text="Il valore esatto della misurazione di prova è 3,";
        assert!(phrase_boundary(text,true).is_none());
        assert!(phrase_boundary(&format!("{text}14"),true).is_none());
    }
}
