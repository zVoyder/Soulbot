//! Synthetic-only local engine benchmark. No microphone, external endpoint,
//! private profile or prompt input; both engines use the production host.
#[cfg(feature="native-http")]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use soulbot_core::{ChatMessage,engines::{LlamaRuntime,LlamaConfig}};
    use std::{path::PathBuf,sync::atomic::AtomicBool,time::Instant};
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.len()<4{return Err("Usage: llama_native_smoke chat|asr CPU_EXE GPU_EXE_OR_- MODEL [MMPROJ SYNTHETIC_16K_WAV EXPECTED_TRANSCRIPT]".into());}
    let config=LlamaConfig{
        executable:PathBuf::from(&args[1]),accelerated_executable:(args[2]!="-").then(||PathBuf::from(&args[2])),
        model:PathBuf::from(&args[3]),model_id:"soulbot-fixture".into(),context_size:Some(4096),thinking:false};
    let cancel=AtomicBool::new(false);
    if args[0]=="chat"{
        let runtime=LlamaRuntime::new(config)?;
        let t=Instant::now();runtime.warm(&cancel)?;
        println!("warm_ms={} accelerated={}",t.elapsed().as_millis(),runtime.is_accelerated());
        for _ in 0..2{
            let t=Instant::now();let mut first=None;
            let response=runtime.reply_stream(&[ChatMessage{role:"user",content:"Answer only with the number: 2+2".into()}],&cancel,&mut |_|{first.get_or_insert(t.elapsed().as_millis());Ok(())})?;
            println!("first_ms={} total_ms={} answer={:?} accelerated={}",first.unwrap_or(0),t.elapsed().as_millis(),response,runtime.is_accelerated());
            if response.trim()!="4"{return Err("Unexpected synthetic answer.".into());}
        }
    }else if args[0]=="asr"&&args.len()==7{
        let runtime=LlamaRuntime::new_audio(config,PathBuf::from(&args[4]))?;
        let wav=std::fs::read(&args[5])?;
        let expected=args[6].to_string_lossy();
        let normalize=|s:&str|s.to_lowercase().chars().filter(|c|c.is_alphanumeric()||c.is_whitespace()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
        let t=Instant::now();runtime.warm(&cancel)?;
        println!("warm_ms={} accelerated={}",t.elapsed().as_millis(),runtime.is_accelerated());
        for language in [Some("it"),None,Some("it")]{
            let t=Instant::now();let text=runtime.transcribe_audio(&wav,language,&cancel)?;
            println!("language={:?} total_ms={} accelerated={} exact={} transcript={:?}",language,t.elapsed().as_millis(),runtime.is_accelerated(),normalize(&text)==normalize(&expected),text);
            if normalize(&text)!=normalize(&expected){return Err("ASR synthetic phrase did not match.".into());}
        }
    }else{return Err("Invalid synthetic benchmark mode.".into());}
    Ok(())
}
#[cfg(not(feature="native-http"))]
fn main(){eprintln!("Enable native-http.");std::process::exit(2);}
