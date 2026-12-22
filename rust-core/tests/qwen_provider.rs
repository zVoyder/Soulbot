#![cfg(all(unix, feature = "native-http", feature = "profiles"))]
use soulbot_core::validate_wave;
use soulbot_core::qwen_provider::*;
use std::{path::PathBuf,fs,sync::{atomic::{AtomicBool,Ordering},Arc},thread,time::{Duration,Instant}};
const PY:&str=r#"
import argparse, base64, io, json, os, struct, sys, time, wave
arg=argparse.ArgumentParser()
for name in ('kind','profile','device','model-dir'): arg.add_argument('--'+name)
cfg=arg.parse_args()
assert all(os.getenv(k) is None for k in ['HF_TOKEN','DISCORD_TOKEN','HTTPS_PROXY','GITHUB_TOKEN'])
assert os.getenv('HF_HUB_OFFLINE')=='1'
i=0
while True:
 raw=sys.stdin.buffer.read(4)
 if not raw:break
 n=struct.unpack('<I',raw)[0]
 req=json.loads(sys.stdin.buffer.read(n))
 i+=1
 ans={k:req[k] for k in ('version','request_id','generation')}
 ans['ok']=True
 op=req['op']
 if op=='warm': ans['ready']=True
 elif op=='transcribe':
  if req['language']=='French': time.sleep(4)
  if req['language']=='German': ans['generation']-=1
  assert len(base64.b64decode(req['audio']))>=44
  ans['transcript']='ciao-'+str(i)
 elif op in ('synthesize','clone_synthesize'):
  assert cfg.kind=='tts'
  if op=='synthesize': assert req['speaker'] in ('Serena','Ryan')
  else:
   assert cfg.profile=='1.7b-base'
   assert len(base64.b64decode(req['reference']))==96044
   assert req['transcript']=='sample text'
  if req['text']=='bad audio': ans['wav']='RkFLRQ=='
  else:
   buf=io.BytesIO()
   with wave.open(buf,'wb') as w:
    w.setnchannels(1);w.setsampwidth(2);w.setframerate(22050)
    w.writeframes(b'\x00\x20'*800)
   ans['wav']=base64.b64encode(buf.getvalue()).decode()
 if req.get('language')=='Spanish':
  sys.stdout.buffer.write(struct.pack('<I',7_000_001));sys.stdout.buffer.flush();break
 b=json.dumps(ans).encode()
 sys.stdout.buffer.write(struct.pack('<I',len(b))+b)
 sys.stdout.buffer.flush()
"#;
fn python()->PathBuf {
    let path=std::env::var_os("SOULBOT_QWEN_TEST_PYTHON").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
    path.canonicalize().expect("fixtures require a local Python3 executable")
}
fn sample_wave()->Vec<u8>{
    let mut out=b"RIFF".to_vec();
    out.extend_from_slice(&1636u32.to_le_bytes());out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());out.extend_from_slice(&16000u32.to_le_bytes());
    out.extend_from_slice(&32000u32.to_le_bytes());out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());out.extend_from_slice(b"data");
    out.extend_from_slice(&1600u32.to_le_bytes());out.resize(1644,0);out
}
fn fixture(kind:Kind,profile:Profile)->(tempfile::TempDir,WorkerConfig){
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path().canonicalize().unwrap();
    let script=root.join("worker.py"); fs::write(&script,PY).unwrap();
    let model=root.join("model");fs::create_dir(&model).unwrap();
    let cache=root.join("cache");fs::create_dir(&cache).unwrap();
    (dir,WorkerConfig{kind,profile,device:Device::Cpu,python:python(),script,model,cache})
}
#[test]
fn warm_reuses_one_process_and_exact_request_envelope(){
    let (_d,cfg)=fixture(Kind::Asr,Profile::Quality);
    let w=QwenSpeechWorker::new(cfg).unwrap(); let c=AtomicBool::new(false);
    w.warm(&c).unwrap();
    assert_eq!(w.transcribe(&sample_wave(),Some("Italian"),&c).unwrap(),"ciao-2");
    assert_eq!(w.transcribe(&sample_wave(),None,&c).unwrap(),"ciao-3");
    w.stop(); assert_eq!(w.warm(&c),Err(Error::Cancelled));
}
#[test]
fn cancellation_and_timeout_kill_the_old_process_and_next_turn_restarts(){
    let (_d,cfg)=fixture(Kind::Asr,Profile::Quality);
    let w=Arc::new(QwenSpeechWorker::with_budget(cfg,Duration::from_millis(650)).unwrap());
    let c=Arc::new(AtomicBool::new(false));
    w.warm(&c).unwrap();
    let start=Instant::now();
    thread::scope(|s|{
        s.spawn(||{thread::sleep(Duration::from_millis(100));c.store(true,Ordering::Release)});
        assert_eq!(w.transcribe(&sample_wave(),Some("French"),&c),Err(Error::Cancelled));
    });
    assert!(start.elapsed()<Duration::from_secs(3));
    c.store(false,Ordering::Release);
    assert_eq!(w.transcribe(&sample_wave(),Some("Italian"),&c).unwrap(),"ciao-1");
    assert_eq!(w.transcribe(&sample_wave(),Some("French"),&c),Err(Error::Timeout));
    assert_eq!(w.transcribe(&sample_wave(),Some("Italian"),&c).unwrap(),"ciao-1");
}
#[test]
fn stale_or_oversize_frames_fail_and_never_return_transcript(){
    let (_d,cfg)=fixture(Kind::Asr,Profile::Quality);
    let w=QwenSpeechWorker::new(cfg).unwrap();let c=AtomicBool::new(false);
    for lang in ["German","Spanish"]{
        assert_eq!(w.transcribe(&sample_wave(),Some(lang),&c),Err(Error::Transport));
        assert_eq!(w.transcribe(&sample_wave(),Some("Italian"),&c).unwrap(),"ciao-1");
    }
}
#[test]
fn tts_returns_only_strict_pcm_and_presets(){ 
    let (_d,cfg)=fixture(Kind::Tts,Profile::Compact);
    let w=QwenSpeechWorker::new(cfg).unwrap();let c=AtomicBool::new(false);
    assert_eq!(w.synthesize("ciao","Italian","Ryan",Some("gentile"),&c),Err(Error::InvalidInput));
    assert_eq!(w.synthesize("ciao","Italian","invented",None,&c),Err(Error::InvalidInput));
    let wav=w.synthesize("ciao","Auto","Serena",None,&c).unwrap();
    assert_eq!(validate_wave(&wav).unwrap().sample_rate,22050);
    assert!(wav[44..].iter().any(|&sample|sample!=0));
    assert_eq!(w.synthesize("bad audio","Italian","Serena",None,&c),Err(Error::Transport));
}
#[test]
fn clone_reference_reaches_only_base_worker_and_requires_bounded_mono_sample(){
    let (_d,cfg)=fixture(Kind::Tts,Profile::Clone);
    let worker=QwenSpeechWorker::new(cfg).unwrap();
    let mut reference=sample_wave();
    reference.resize(96044,0);
    reference[4..8].copy_from_slice(&96036u32.to_le_bytes());
    reference[40..44].copy_from_slice(&96000u32.to_le_bytes());
    let cancel=AtomicBool::new(false);
    assert_eq!(worker.synthesize("text","Auto","Serena",None,&cancel),Err(Error::InvalidInput));
    assert_eq!(worker.synthesize_clone("text","Auto",&sample_wave(),Some("sample text"),&cancel),Err(Error::InvalidInput));
    let out=worker.synthesize_clone("text","Auto",&reference,Some("sample text"),&cancel).unwrap();
    assert_eq!(validate_wave(&out).unwrap().sample_rate,22050);
    let (_other,cfg)=fixture(Kind::Tts,Profile::Quality);
    assert_eq!(QwenSpeechWorker::new(cfg).unwrap().synthesize_clone("text","Auto",&reference,None,&cancel),Err(Error::InvalidInput));
}

#[test]
fn missing_package_fails_closed_before_start(){
    let (_d,mut cfg)=fixture(Kind::Tts,Profile::Quality);
    cfg.script.set_file_name("missing.py");
    assert!(matches!(QwenSpeechWorker::new(cfg),Err(Error::NotInstalled)));
}
