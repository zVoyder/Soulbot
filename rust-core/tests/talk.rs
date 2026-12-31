use soulbot_core::{ChatMessage,TalkCoordinator,TalkError,TalkRuntime,TalkStage,validate_wave};
use std::sync::{Barrier, Mutex, atomic::{AtomicBool,Ordering}};

fn wave()->Vec<u8>{
    let mut out=Vec::new();out.extend(b"RIFF");out.extend(38u32.to_le_bytes());out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());out.extend(1u16.to_le_bytes());out.extend(1u16.to_le_bytes());
    out.extend(16_000u32.to_le_bytes());out.extend(32_000u32.to_le_bytes());out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());out.extend(b"data");out.extend(2u32.to_le_bytes());out.extend([0,0]);out
}
#[derive(Default)]
struct LocalFixture(Mutex<Vec<ChatMessage>>);
impl TalkRuntime for LocalFixture {
    fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("Ciao Mario".into())}
    fn reply(&self,prompt:&[ChatMessage],_:&AtomicBool)->Result<String,String>{
        *self.0.lock().unwrap()=prompt.to_vec();Ok("Ciao".into())
    }
    fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{Ok(wave())}
}

#[test]
fn rejects_malformed_audio_and_accepts_real_pcm_shape(){
    assert_eq!(validate_wave(&wave()).unwrap().frames,1);
    let mut malformed=wave();malformed[34]=8;
    assert_eq!(validate_wave(&malformed),Err(TalkError::InvalidAudio));
    let mut truncated=wave();truncated.pop();
    assert_eq!(validate_wave(&truncated),Err(TalkError::InvalidAudio));
}

#[test]
fn talks_through_local_stages_and_uses_the_chosen_soul(){
    let c=TalkCoordinator::new();
    let runtime=LocalFixture::default();let stages=Mutex::new(Vec::new());
    let result=c.talk(&runtime,"first",&wave(),"You are Mario.",|stage,_|stages.lock().unwrap().push(stage)).unwrap();
    assert_eq!(result.transcript,"Ciao Mario");assert_eq!(result.reply,"Ciao");assert_eq!(result.wav,wave());
    assert_eq!(*stages.lock().unwrap(),vec![TalkStage::Transcribing,TalkStage::Thinking,TalkStage::Speaking]);
    assert_eq!(runtime.0.lock().unwrap()[0].content,"You are Mario.");
    c.output_finished("first");
    c.talk(&runtime,"second",&wave(),"You are Mario.",|_,_|{}).unwrap();
    assert_eq!(runtime.0.lock().unwrap().len(),4);
    c.stop();
    c.talk(&runtime,"third",&wave(),"You are Paula.",|_,_|{}).unwrap();
    assert_eq!(runtime.0.lock().unwrap().len(),2);
}

#[test]
fn late_result_cannot_escape_after_interruption(){
    struct Blocking { entered:Barrier, release:Barrier }
    impl TalkRuntime for Blocking {
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("First".into())}
        fn reply(&self,_:&[ChatMessage],cancel:&AtomicBool)->Result<String,String>{
            self.entered.wait(); self.release.wait();
            assert!(cancel.load(Ordering::Acquire)); Ok("Late".into())
        }
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{panic!("cancelled answer spoke")}
    }
    let c=TalkCoordinator::new();let blocked=Blocking{entered:Barrier::new(2),release:Barrier::new(2)};
    std::thread::scope(|s|{
        let first=s.spawn(||c.talk(&blocked,"first",&wave(),"",|_,_|{}));
        blocked.entered.wait();
        c.interrupt("first");
        assert_eq!(c.talk(&LocalFixture::default(),"second",&wave(),"",|_,_|{}).unwrap().reply,"Ciao");
        blocked.release.wait();
        assert_eq!(first.join().unwrap(),Err(TalkError::Cancelled));
    });
}

#[test]
fn interrupted_playback_keeps_user_context_but_forgets_unheard_assistant_text(){
    let c=TalkCoordinator::new();
    let runtime=LocalFixture::default();
    c.talk(&runtime,"first",&wave(),"",|_,_|{}).unwrap();
    c.interrupt("first");
    c.output_finished("first"); // delayed player event after barge-in
    c.talk(&runtime,"second",&wave(),"",|_,_|{}).unwrap();
    let prompt=runtime.0.lock().unwrap();
    assert!(!prompt.iter().any(|message|message.role=="assistant"));
    assert_eq!(prompt.iter().filter(|message| message.role=="user").count(),1);
    assert!(prompt.last().unwrap().content.contains("Previous interrupted request"));
}

#[test]
fn completed_playback_and_newer_output_ignore_old_callbacks(){
    let c=TalkCoordinator::new();
    let runtime=LocalFixture::default();
    c.talk(&runtime,"first",&wave(),"",|_,_|{}).unwrap();
    c.output_finished("first");
    c.interrupt("first");
    c.talk(&runtime,"second",&wave(),"",|_,_|{}).unwrap();
    c.output_finished("first"); // cannot acknowledge second
    c.interrupt("first"); // cannot discard second
    c.interrupt("second"); // still unplayed
    c.talk(&runtime,"third",&wave(),"",|_,_|{}).unwrap();
    let prompt=runtime.0.lock().unwrap();
    assert_eq!(prompt.iter().filter(|message|message.role=="assistant").count(),1);
    assert!(prompt.last().unwrap().content.contains("Previous interrupted request"));
}

#[test]
fn failed_unacknowledged_playback_stays_out_of_the_next_reply(){
    let c=TalkCoordinator::new();
    let runtime=LocalFixture::default();
    c.talk(&runtime,"failed-output",&wave(),"",|_,_|{}).unwrap();
    c.talk(&runtime,"next",&wave(),"",|_,_|{}).unwrap();
    assert!(!runtime.0.lock().unwrap().iter().any(|entry|entry.role=="assistant"));
}

#[test]
fn streaming_speaks_a_complete_phrase_before_model_finishes() {
    struct Streaming { emitted: AtomicBool }
    impl TalkRuntime for Streaming {
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("Test".into())}
        fn reply(&self,_:&[ChatMessage],_:&AtomicBool)->Result<String,String>{panic!("batch path")}
        fn reply_stream(&self,_:&[ChatMessage],_:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
            emit("This is the first ")?;
            assert!(!self.emitted.load(Ordering::Acquire));
            emit("spoken sentence. ")?;
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(2);
            while !self.emitted.load(Ordering::Acquire)&&std::time::Instant::now()<deadline{
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(self.emitted.load(Ordering::Acquire));
            emit("Another sentence.")?;
            Ok("This is the first spoken sentence. Another sentence.".into())
        }
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{Ok(wave())}
    }
    let c=TalkCoordinator::new();
    let runtime=Streaming{emitted:AtomicBool::new(false)};
    let mut chunks=vec![];
    let result=c.talk_streaming(&runtime,"first",&wave(),"",|_,_|{},&mut |sequence,wav|{
        runtime.emitted.store(true,Ordering::Release);
        assert_eq!(wav,wave());
        chunks.push(sequence);
        Ok(())
    }).unwrap();
    assert_eq!(chunks,vec![0,1]);
    assert_eq!(result.reply,"This is the first spoken sentence. Another sentence.");
    assert!(result.wav.is_empty());
}

#[test]
fn actual_subphrase_audio_is_emitted_as_generated_and_cancelled_immediately(){
    struct Live { sent:AtomicBool, completed:AtomicBool }
    impl TalkRuntime for Live{
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("test".into())}
        fn reply(&self,_:&[ChatMessage],_:&AtomicBool)->Result<String,String>{Ok("A real streaming sentence.".into())}
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{panic!("must not wait for full audio")}
        fn synthesize_stream(&self,_:&str,_:&AtomicBool,emit:&mut dyn FnMut(&[u8])->Result<(),String>)->Result<(),String>{
            emit(&wave())?;assert!(self.sent.load(Ordering::Acquire));
            emit(&wave())?;self.completed.store(true,Ordering::Release);Ok(())
        }
    }
    let runtime=Live{sent:AtomicBool::new(false),completed:AtomicBool::new(false)};
    let coordinator=TalkCoordinator::new();let mut blocks=Vec::new();
    let reply=coordinator.talk_streaming(&runtime,"live",&wave(),"",|_,_|{},&mut |seq,_|{
        assert!(!runtime.completed.load(Ordering::Acquire));
        blocks.push(seq);runtime.sent.store(true,Ordering::Release);Ok(())
    }).unwrap();
    assert_eq!(blocks,vec![0,1]);assert!(reply.wav.is_empty());
    runtime.sent.store(false,Ordering::Release);runtime.completed.store(false,Ordering::Release);
    let mut count=0;
    let result=coordinator.talk_streaming(&runtime,"interrupt",&wave(),"",|_,_|{},&mut |_,_|{
        count+=1;runtime.sent.store(true,Ordering::Release);coordinator.interrupt("interrupt");Ok(())
    });
    assert!(result.is_err());assert_eq!(count,1);assert!(!runtime.completed.load(Ordering::Acquire));
}


#[test]
fn generation_continues_while_cpu_speech_is_in_progress(){
    struct Parallel{voice_started:AtomicBool,second_generated:AtomicBool}
    fn wait(flag:&AtomicBool)->Result<(),String>{
        let deadline=std::time::Instant::now()+std::time::Duration::from_secs(2);
        while !flag.load(Ordering::Acquire){
            if std::time::Instant::now()>deadline{return Err("Parallel pipeline timed out.".into());}
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Ok(())
    }
    impl TalkRuntime for Parallel{
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("test".into())}
        fn reply(&self,_:&[ChatMessage],_:&AtomicBool)->Result<String,String>{panic!("batch path")}
        fn reply_stream(&self,_:&[ChatMessage],_:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
            emit("This is the first sentence. ")?;
            wait(&self.voice_started)?;
            emit("This is the second sentence.")?;
            self.second_generated.store(true,Ordering::Release);
            Ok("This is the first sentence. This is the second sentence.".into())
        }
        fn synthesize(&self,text:&str,_:&AtomicBool)->Result<Vec<u8>,String>{
            if text.contains("first"){self.voice_started.store(true,Ordering::Release);wait(&self.second_generated)?;}
            Ok(wave())
        }
    }
    let runtime=Parallel{voice_started:AtomicBool::new(false),second_generated:AtomicBool::new(false)};
    let coordinator=TalkCoordinator::new();
    let mut sequences=Vec::new();
    let reply=coordinator.talk_streaming(&runtime,"parallel",&wave(),"",|_,_|{},&mut |seq,_|{sequences.push(seq);Ok(())}).unwrap();
    assert_eq!(sequences,vec![0,1]);
    assert_eq!(reply.reply,"This is the first sentence. This is the second sentence.");
}

#[test]
fn formatted_multiline_model_reply_is_speakable_without_losing_human_visible_text(){
    struct Multiline(Mutex<Vec<String>>);
    impl TalkRuntime for Multiline{
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("Ciao".into())}
        fn reply(&self,_:&[ChatMessage],_:&AtomicBool)->Result<String,String>{Ok("Ciao Denis!\n\nEcco una risposta con\ttesto italiano. 😂".into())}
        fn synthesize(&self,text:&str,_:&AtomicBool)->Result<Vec<u8>,String>{
            if text.chars().any(char::is_control){return Err("Invalid native speech text".into())}
            self.0.lock().unwrap().push(text.to_owned());Ok(wave())
        }
    }
    let runtime=Multiline(Mutex::new(Vec::new()));let coordinator=TalkCoordinator::new();
    let result=coordinator.talk(&runtime,"plain",&wave(),"",|_,_|{}).unwrap();
    assert!(result.reply.contains("\n\n"));
    assert!(result.reply.contains("😂"));
    assert_eq!(runtime.0.lock().unwrap()[0],"Ciao Denis! Ecco una risposta con testo italiano. Ah ah!");
    coordinator.stop();
    coordinator.talk_streaming(&runtime,"stream",&wave(),"",|_,_|{},&mut |_,_|Ok(())).unwrap();
    assert!(runtime.0.lock().unwrap().iter().all(|text|!text.chars().any(char::is_control)));
}

#[test]
fn full_call_keeps_older_relevant_exchanges_and_checkpoints_confirmed_output(){
    struct Conversation { next:Mutex<String>, prompt:Mutex<Vec<ChatMessage>> }
    impl TalkRuntime for Conversation {
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok(self.next.lock().unwrap().clone())}
        fn reply(&self,p:&[ChatMessage],_:&AtomicBool)->Result<String,String>{*self.prompt.lock().unwrap()=p.to_vec();Ok("A reply".into())}
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{Ok(wave())}
    }
    let c=TalkCoordinator::new();let runtime=Conversation{next:Mutex::new("The secret project is Starforge.".into()),prompt:Mutex::new(vec![])};
    c.talk(&runtime,"first",&wave(),"",|_,_|{}).unwrap();c.output_finished("first");
    for i in 0..15{
        *runtime.next.lock().unwrap()="A later unrelated exchange. ".repeat(20);
        let id=format!("turn-{i}");c.talk(&runtime,&id,&wave(),"",|_,_|{}).unwrap();c.output_finished(&id);
    }
    let checkpoint=c.conversation_checkpoint().unwrap();assert_eq!(checkpoint.covered,32);
    *runtime.next.lock().unwrap()="Remind me about Starforge.".into();
    c.talk(&runtime,"last",&wave(),"",|_,_|{}).unwrap();
    assert!(runtime.prompt.lock().unwrap().iter().any(|m|m.content.contains("secret project is Starforge")));
    c.interrupt("last");let closed=c.finish_conversation().unwrap();assert_eq!(closed.covered,33);assert!(closed.semantic_input.contains("Remind me about Starforge"));
    assert!(c.finish_conversation().is_none());
}
#[test]
fn opening_greeting_is_generated_once_and_only_confirmed_call_context(){
    let c=TalkCoordinator::new();let runtime=LocalFixture::default();let mut blocks=0;
    let opening=soulbot_core::voice_reply::opening_messages("Kind companion","Italian",false,false);
    let greet=c.opening_greeting_streaming(&runtime,"greet-one",&opening,&mut |seq,wav|{
        assert_eq!(seq,0);assert_eq!(wav,wave());blocks+=1;Ok(())
    }).unwrap();
    assert_eq!(blocks,1);assert!(greet.transcript.is_empty());assert_eq!(greet.reply,"Ciao");
    assert_eq!(*runtime.0.lock().unwrap(),opening);
    assert!(opening[0].content.contains("Language: Italian"));
    assert!(opening[0].content.contains("prior local conversations"));
    assert!(c.conversation_checkpoint().is_none());
    c.output_finished("greet-one");
    let again=c.opening_greeting_streaming(&runtime,"greet-two",&opening,&mut |_,_|panic!("repeated greeting")).unwrap();
    assert!(again.reply.is_empty());
    c.talk(&runtime,"user-turn",&wave(),"Soul",|_,_|{}).unwrap();
    let prompt=runtime.0.lock().unwrap();
    assert!(!prompt[0].content.contains("Internal call-start event"));
    assert_eq!(prompt.iter().filter(|x|x.role=="user").count(),1);
    assert_eq!(prompt.iter().filter(|x|x.role=="assistant").count(),0);
    drop(prompt);c.output_finished("user-turn");
    assert!(!c.finish_conversation().unwrap().semantic_input.contains("Internal call-start event"));
}
#[test]
fn interrupted_opening_is_not_remembered_or_repeated_and_greeting_only_is_not_saved(){
    let c=TalkCoordinator::new();let runtime=LocalFixture::default();
    let opening=soulbot_core::voice_reply::opening_messages("Soul","Italian",false,false);
    c.opening_greeting_streaming(&runtime,"greet",&opening,&mut |_,_|Ok(())).unwrap();
    c.interrupt("greet");c.output_finished("greet");
    assert!(c.opening_greeting_streaming(&runtime,"again",&opening,&mut |_,_|panic!("repeated greeting")).unwrap().reply.is_empty());
    c.talk(&runtime,"real-user",&wave(),"Soul",|_,_|{}).unwrap();
    assert!(!runtime.0.lock().unwrap()[0].content.contains("Internal call-start event"));
    c.stop();
    c.opening_greeting_streaming(&runtime,"new-greet",&opening,&mut |_,_|Ok(())).unwrap();
    c.output_finished("new-greet");assert!(c.finish_conversation().is_none());
}

#[test]
fn interrupted_played_prefix_enters_context_but_unheard_suffix_does_not(){
    struct Captions{prompt:Mutex<Vec<ChatMessage>>,events:Mutex<Vec<(u32,Option<u32>,String)>>}
    impl TalkRuntime for Captions{
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("A new question".into())}
        fn reply(&self,p:&[ChatMessage],_:&AtomicBool)->Result<String,String>{
            *self.prompt.lock().unwrap()=p.to_vec();
            Ok("This is the spoken prefix. This is the unheard remainder.".into())
        }
        fn live_phrase(&self,first:u32,end:Option<u32>,text:&str){
            self.events.lock().unwrap().push((first,end,text.to_owned()));
        }
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{Ok(wave())}
    }
    let runtime=Captions{prompt:Mutex::new(vec![]),events:Mutex::new(vec![])};
    let c=TalkCoordinator::new();
    c.talk_streaming(&runtime,"first",&wave(),"",|_,_|{},&mut |seq,_|{
        let e=runtime.events.lock().unwrap();
        assert!(e.iter().any(|(start,end,_)|*start==seq&&end.is_none()));
        Ok(())
    }).unwrap();
    c.interrupt_played("first",1);
    c.talk(&runtime,"next",&wave(),"",|_,_|{}).unwrap();
    let prompt=runtime.prompt.lock().unwrap();
    let spoken=prompt.iter().filter(|m|m.role=="assistant").map(|m|m.content.as_str()).collect::<Vec<_>>();
    assert_eq!(spoken,vec!["This is the spoken prefix."]);
    assert!(!spoken.join(" ").contains("unheard"));
    drop(prompt);
    let active=TalkCoordinator::new();
    let interrupted=active.talk_streaming(&runtime,"active",&wave(),"",|_,_|{},&mut |sequence,_|{
        if sequence==1{active.interrupt_played("active",1);}
        Ok(())
    });
    assert!(interrupted.is_err());
    active.talk(&runtime,"next",&wave(),"",|_,_|{}).unwrap();
    let prompt=runtime.prompt.lock().unwrap();
    assert_eq!(prompt.iter().filter(|m|m.role=="assistant").map(|m|m.content.as_str()).collect::<Vec<_>>(),vec!["This is the spoken prefix."]);
}

#[test]
fn repeated_voice_pcm_is_bounded_even_when_sequence_ids_are_fresh(){
    struct Loop;
    impl TalkRuntime for Loop{
        fn transcribe(&self,_:&[u8],_:&AtomicBool)->Result<String,String>{Ok("test".into())}
        fn reply(&self,_:&[ChatMessage],_:&AtomicBool)->Result<String,String>{Ok("A short reply.".into())}
        fn synthesize(&self,_:&str,_:&AtomicBool)->Result<Vec<u8>,String>{panic!("stream expected")}
        fn synthesize_stream(&self,_:&str,_:&AtomicBool,emit:&mut dyn FnMut(&[u8])->Result<(),String>)->Result<(),String>{
            let mut packet=wave()[..44].to_vec();
            let frames=6400usize;
            packet[4..8].copy_from_slice(&((36+frames*2) as u32).to_le_bytes());
            packet[40..44].copy_from_slice(&((frames*2) as u32).to_le_bytes());
            for i in 0..frames {packet.extend_from_slice(&((i as i16%511)*12-2000).to_le_bytes());}
            for _ in 0..15{emit(&packet)?;}
            Ok(())
        }
    }
    let mut count=0;
    let result=TalkCoordinator::new().talk_streaming(&Loop,"loop",&wave(),"",|_,_|{},&mut |_,_|{count+=1;Ok(())});
    assert!(matches!(result,Err(TalkError::Engine(ref message)) if message.contains("Repeated voice")));
    assert_eq!(count,2);
}

#[test]
fn long_nonrepeating_voice_has_diagnostic_duration_bounds(){
    let mut guard=soulbot_core::SpeechLoopGuard::new("Ciao");
    for block in 0..21 {
        let mut packet=wave()[..44].to_vec();
        let frames=6400usize;
        packet[4..8].copy_from_slice(&((36+frames*2) as u32).to_le_bytes());
        packet[40..44].copy_from_slice(&((frames*2) as u32).to_le_bytes());
        for i in 0..frames {packet.extend_from_slice(&((i as i16%511)*12-2000+block*17).to_le_bytes());}
        let result=guard.observe(&packet);
        if block<20 {assert!(result.is_ok());}else{assert_eq!(result.unwrap_err(),"Voice synthesis exceeded the expected phrase duration (8400 ms generated; 8000 ms limit).");}
    }
}
