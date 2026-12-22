#![cfg(all(not(windows),feature="catalogue", feature="profiles"))]
#[path="../../rust-desktop/src/qwen_speech.rs"] mod qwen_speech;
use qwen_speech::{Choice,ManagedSpeech};
use soulbot_core::qwen_provider::Kind;
use std::sync::atomic::AtomicBool;

#[test]
fn unsupported_application_build_does_not_expose_or_start_qwen(){
    let root=tempfile::tempdir().unwrap();
    let provider=ManagedSpeech::new(root.path().to_owned(),None);
    let cancel=AtomicBool::new(false);
    let voice=Choice::lookup("qwen3-tts-quality-it-serena",Kind::Tts).unwrap();
    assert_eq!(voice.title(),"Qwen3-TTS 1.7B · Serena (multilingual)");
    assert_eq!(voice.bytes(),4_520_217_432);
    assert!(provider.refresh(&cancel).is_empty());
    assert!(!provider.ready(voice));
    assert!(provider.worker(voice,&cancel).is_err());
}
