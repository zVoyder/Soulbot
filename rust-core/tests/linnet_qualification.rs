// Run explicitly with verified local files, never downloads models.
#![cfg(feature="catalogue")]
use soulbot_core::{native_tts::{NativeTtsConfig,NativeTtsWorker,NativeDevice},validate_wave};
use std::{path::PathBuf,sync::atomic::{AtomicBool,Ordering},time::Instant};
#[test]
#[ignore="requires verified, optional local Linnet runtime/model"]
fn actual_linnet_warm_stream_and_recovery(){
    let path=|key|PathBuf::from(std::env::var_os(key).expect(key));
    let worker=NativeTtsWorker::new(NativeTtsConfig{executable:path("SOULBOT_TEST_LINNET_BIN"),talker:path("SOULBOT_TEST_LINNET_WEIGHTS"),codec:path("SOULBOT_TEST_LINNET_TOKENIZER"),cache:path("SOULBOT_TEST_LINNET_CACHE"),device:NativeDevice::Cpu}).unwrap();
    let cancel=AtomicBool::new(false);
    let warm=Instant::now();worker.warm(&cancel).unwrap();eprintln!("Linnet warm-up {:?}",warm.elapsed());
    for (speaker,text) in [("f1","Hello there. I am ready to help."),("m1","The quick brown fox jumps over the lazy dog.")]{
        let start=Instant::now();let mut frames=0;let mut parts=0;let mut first=None;
        worker.synthesize_stream(text,"english",speaker,&cancel,|wav|{
            let format=validate_wave(&wav).unwrap();assert_eq!((format.channels,format.sample_rate),(1,24000));
            first.get_or_insert_with(||start.elapsed());frames+=format.frames;parts+=1;Ok(())
        }).unwrap();
        assert!(frames>12_000&&parts>=2);eprintln!("{speaker} first {:?}, total {:?}, {parts} chunks, {frames} samples",first.unwrap(),start.elapsed());
    }
    let canceled=worker.synthesize_stream("This is an interrupted test of streaming audio.","english","f1",&cancel,|_|{
        cancel.store(true,Ordering::Release);Ok(())
    });
    assert!(canceled.is_err());cancel.store(false,Ordering::Release);
    let recovered=worker.synthesize("Ready again.","english","m1",&cancel).unwrap();
    assert!(validate_wave(&recovered).unwrap().frames>1_000);
}
