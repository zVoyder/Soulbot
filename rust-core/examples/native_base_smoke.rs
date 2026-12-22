//! Offline native Base benchmark for a synthetic, non-identifying PCM WAV.
//! Usage: native_base_smoke SIDECAR TALKER TOKENIZER PRIVATE_CACHE REFERENCE_WAV
#[cfg(feature="profiles")]
fn main() -> Result<(), String> {
    use soulbot_core::native_tts::{NativeDevice, NativeTtsConfig, NativeTtsWorker};
    use std::{path::PathBuf, sync::atomic::{AtomicBool, Ordering}, time::Instant};
    let args:Vec<PathBuf>=std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len()!=5 {return Err("Supply sidecar, talker, tokenizer, existing private cache and synthetic WAV.".into());}
    let reference=std::fs::read(&args[4]).map_err(|_|"Could not read synthetic reference.")?;
    let worker=NativeTtsWorker::new_base(NativeTtsConfig{executable:args[0].clone(),talker:args[1].clone(),codec:args[2].clone(),cache:args[3].clone(),device:NativeDevice::Cpu},&reference,Some("Ciao, questa è una breve prova della voce locale."))?;
    let cancel=AtomicBool::new(false);
    let start=Instant::now();worker.warm(&cancel)?;
    println!("warm_and_prepare_seconds={:.3}",start.elapsed().as_secs_f64());
    for sentence in ["Ciao, come posso aiutarti?", "Oggi è una bella giornata."]{
        let start=Instant::now(); let mut frames=0;let mut chunks=0;let mut first=None;
        worker.synthesize_clone_stream(sentence,"italian",&cancel,|wav|{
            let shape=soulbot_core::validate_wave(&wav).map_err(|_|"Invalid streamed WAV.")?;
            if chunks==0{first=Some(start.elapsed().as_secs_f64());}
            frames+=shape.frames;chunks+=1;Ok(())
        })?;
        println!("first_pcm_seconds={:.3} total_seconds={:.3} audio_seconds={:.3} chunks={}",first.ok_or("No PCM emitted.")?,start.elapsed().as_secs_f64(),frames as f64/24000.,chunks);
    }
    let mut chunks=0;let start=Instant::now();
    assert!(worker.synthesize_clone_stream("Ciao, come posso aiutarti?","italian",&cancel,|_|{chunks+=1;cancel.store(true,Ordering::Release);Ok(())}).is_err());
    assert_eq!(chunks,1);println!("cancel_seconds={:.3}",start.elapsed().as_secs_f64());
    cancel.store(false,Ordering::Release);let start=Instant::now();worker.warm(&cancel)?;
    println!("restart_and_prepare_seconds={:.3}",start.elapsed().as_secs_f64());
    Ok(())
}
#[cfg(not(feature="profiles"))]
fn main(){eprintln!("Enable the profiles feature.");std::process::exit(2);}
