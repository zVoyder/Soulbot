// Run explicitly on Windows with verified official local artifacts.
#![cfg(all(feature="catalogue",windows))]
use soulbot_core::{pocket_tts::{PocketTts,PocketTtsConfig},validate_wave};
use std::{path::PathBuf,sync::atomic::{AtomicBool,Ordering},time::Instant};
#[test]
#[ignore="requires verified, optional local Pocket TTS runtime/model"]
fn actual_pocket_italian_stream_and_recovery(){
    let path=|key|PathBuf::from(std::env::var_os(key).expect(key));
    let voice=PocketTts::new(PocketTtsConfig{executable:path("SOULBOT_TEST_POCKET_BIN"),model_dir:path("SOULBOT_TEST_POCKET_MODEL"),cache:path("SOULBOT_TEST_POCKET_CACHE")}).unwrap();
    let cancel=AtomicBool::new(false);
    for text in ["Ciao, oggi il cielo è sereno.","Buongiorno, come stai questa mattina?","Possiamo risolvere questo problema insieme."]{
        let start=Instant::now();let mut first=None;let mut frames=0;let mut parts=0;
        voice.synthesize_stream(text,&cancel,|wav|{
            let format=validate_wave(&wav).unwrap();assert_eq!((format.channels,format.sample_rate),(1,24000));
            first.get_or_insert_with(||start.elapsed());frames+=format.frames;parts+=1;Ok(())
        }).unwrap();
        assert!(frames>12_000&&parts>=2);eprintln!("Pocket first {:?}, total {:?}, {parts} chunks, {frames} samples",first.unwrap(),start.elapsed());
    }
    let stopped=voice.synthesize_stream("Questa frase sarà interrotta durante la riproduzione.",&cancel,|_|{
        cancel.store(true,Ordering::Release);Ok(())
    });
    assert!(stopped.is_err());cancel.store(false,Ordering::Release);
    assert!(validate_wave(&voice.synthesize("Sono di nuovo pronto.",&cancel).unwrap()).unwrap().frames>1_000);
}
