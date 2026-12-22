//! Offline real Qwen ASR host example. Inputs must be previously digest-verified
//! runtime/model files and a synthetic, known mono PCM16/16 kHz sample.
#[cfg(all(feature="native-http",feature="profiles"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use soulbot_core::qwen_provider::{Device,Kind,Profile,QwenSpeechWorker,WorkerConfig};
    use std::{path::PathBuf,sync::atomic::AtomicBool,time::Instant};
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.len()!=6{return Err("Usage: qwen_asr_smoke PYTHON WORKER MODEL_DIR CACHE_DIR SYNTHETIC_16K_WAV EXPECTED_PHRASE".into());}
    let worker=QwenSpeechWorker::new(WorkerConfig{kind:Kind::Asr,profile:Profile::Compact,device:Device::Cpu,
        python:PathBuf::from(&args[0]),script:PathBuf::from(&args[1]),model:PathBuf::from(&args[2]),cache:PathBuf::from(&args[3])})?;
    let audio=std::fs::read(PathBuf::from(&args[4]))?;
    let expected=args[5].to_str().ok_or("Expected phrase is not UTF-8")?;
    fn norm(text:&str)->String{text.to_lowercase().split(|c:char|!c.is_alphanumeric()).filter(|p|!p.is_empty()).collect::<Vec<_>>().join(" ")}
    let cancel=AtomicBool::new(false);
    let now=Instant::now();worker.warm(&cancel)?;println!("warm_seconds={:.3}",now.elapsed().as_secs_f64());
    for (mode,lang) in [("explicit",Some("Italian")),("auto",None)] {
        let now=Instant::now();let transcript=worker.transcribe(&audio,lang,&cancel)?;
        println!("{mode}_seconds={:.3} transcript={:?}",now.elapsed().as_secs_f64(),transcript);
        if norm(&transcript)!=norm(expected){return Err("Synthetic reference transcript did not match expected text".into());}
    }
    println!("PASS actual native Rust worker recognized the known phrase in both modes.");
    Ok(())
}
#[cfg(not(all(feature="native-http",feature="profiles")))]
fn main(){eprintln!("Enable native-http and profiles.");std::process::exit(2);}
