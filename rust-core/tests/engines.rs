#![cfg(unix)]
use soulbot_core::engines::{EngineError,PiperConfig,WhisperConfig};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool,AtomicU64,Ordering};
use std::thread;
use std::time::{Duration,Instant};

static COUNTER:AtomicU64=AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
 fn new()->Self{
  let dir=std::env::temp_dir().join(format!("soulbot-engines-test-{}-{}",std::process::id(),COUNTER.fetch_add(1,Ordering::Relaxed)));
  fs::create_dir(&dir).unwrap();Self(dir)
 }
 fn write(&self,name:&str,bytes:impl AsRef<[u8]>)->PathBuf{
  let path=self.0.join(name);fs::write(&path,bytes).unwrap();path
 }
 fn executable(&self,name:&str,source:&str)->PathBuf{
  let path=self.write(name,source);let mut p=fs::metadata(&path).unwrap().permissions();
  p.set_mode(0o700);fs::set_permissions(&path,p).unwrap();path
 }
}
impl Drop for Fixture{
 fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}
}
fn wave()->Vec<u8>{
 let mut out=b"RIFF".to_vec();
 out.extend(38u32.to_le_bytes());out.extend(b"WAVEfmt ");out.extend(16u32.to_le_bytes());
 out.extend(1u16.to_le_bytes());out.extend(1u16.to_le_bytes());out.extend(16000u32.to_le_bytes());
 out.extend(32000u32.to_le_bytes());out.extend(2u16.to_le_bytes());out.extend(16u16.to_le_bytes());
 out.extend(b"data");out.extend(2u32.to_le_bytes());out.extend([0,0]);out
}
#[test]
fn whisper_and_piper_speech_use_real_local_fixture_processes(){
 let f=Fixture::new();
 let model=f.write("speech model.ggml",b"fixture");
 let whisper=f.executable("fake-whisper",r#"#!/bin/sh
set -eu
test -z "${DISCORD_TOKEN:-}"
test "$1" = -m
test -f "$2"
test "$3" = -f
test -f "$4"
test "$5" = -l
test "$6" = it
test "$7" = -otxt
test "$8" = -of
printf 'Ciao Soulbot!\n' > "$9.txt"
"#);
 let cancel=AtomicBool::new(false);
 let config=WhisperConfig{executable:whisper,model,language:Some("it".into())};
 assert_eq!(config.transcribe(&wave(),&cancel).unwrap(),"Ciao Soulbot!");

 let model=f.write("voice model.onnx",wave());
 f.write("voice model.onnx.json",b"{}");
 let piper=f.executable("fake-piper",r#"#!/bin/sh
set -eu
test -z "${DISCORD_TOKEN:-}"
test "$1" = -m
test -f "$2"
test "$3" = -f
test "$5" = -c
test -f "$6"
IFS= read -r message
test "$message" = 'Ciao; $(not a shell) a capo'
cp -- "$2" "$4"
"#);
 let config=PiperConfig{executable:piper,model,config:None};
 assert_eq!(config.synthesize("Ciao; $(not a shell)\na capo",&cancel).unwrap(),wave());
}
#[test]
fn rejects_bad_inputs_and_stops_a_running_speech_process(){
 let f=Fixture::new();
 let model=f.write("speech model.ggml",b"fixture");
 let slow=f.executable("fake-slow-whisper","#!/bin/sh\nexec sleep 30\n");
 let config=WhisperConfig{executable:slow,model,language:None};
 let cancel=AtomicBool::new(false);
 assert!(matches!(config.transcribe(b"not a WAV",&cancel),Err(EngineError::InvalidInput(_))));
 let started=Instant::now();
 thread::scope(|scope|{
  scope.spawn(||{thread::sleep(Duration::from_millis(100));cancel.store(true,Ordering::Release);});
  assert!(matches!(config.transcribe(&wave(),&cancel),Err(EngineError::Cancelled)));
 });
 assert!(started.elapsed()<Duration::from_secs(3));
}

#[cfg(feature="native-http")]
#[test]
fn authenticated_llama_loopback_is_warm_and_restarts_after_cancellation(){
 use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
 use soulbot_core::ChatMessage;
 let f=Fixture::new();
 let model=f.write("chat model.gguf",b"fixture");
 let executable=f.executable("fake-llama",r#"#!/usr/bin/env python3
import http.server, json, os, sys, time
args = sys.argv[1:]
def arg(name): return args[args.index(name)+1]
assert arg('--host') == '127.0.0.1'
assert '--no-webui' in args
assert 'DISCORD_TOKEN' not in os.environ
with open(arg('--api-key-file'), encoding='ascii') as f: token = f.read().strip()
assert len(token) == 64
class Handler(http.server.BaseHTTPRequestHandler):
 def verify(self): return self.headers['Authorization'] == 'Bearer ' + token
 def output(self, status, value):
  data = json.dumps(value).encode()
  self.send_response(status);self.send_header('Content-Length', str(len(data)));self.end_headers();self.wfile.write(data)
 def do_GET(self):
  if not self.verify(): return self.output(401,{})
  assert self.path == '/v1/models'
  return self.output(200, {'data': [{'id':arg('--alias')}]})
 def do_POST(self):
  if not self.verify(): return self.output(401,{})
  assert self.path == '/v1/chat/completions'
  body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  assert body['model'] == arg('--alias') and body['chat_template_kwargs']['enable_thinking'] is False
  if body['messages'][-1]['content'] == 'wait': time.sleep(30)
  return self.output(200, {'choices':[{'message':{'content':str(os.getpid())}}]})
http.server.HTTPServer(('127.0.0.1', int(arg('--port'))), Handler).serve_forever()
"#);
 let accelerator=f.executable("fake-vulkan",r#"#!/usr/bin/env python3
import sys
from pathlib import Path
args=sys.argv[1:]
assert args[args.index('--n-gpu-layers')+1]=='auto'
p=Path(args[args.index('--model')+1]).parent/'gpu-attempts'
with p.open('a') as out:out.write('attempt\n')
sys.exit(1)
"#);
 let marker=f.0.join("gpu-attempts");
 let llama=LlamaRuntime::new(LlamaConfig{executable,accelerated_executable:Some(accelerator),model,model_id:"fixture-chat".into(),context_size:None,thinking:false}).unwrap();
 let cancel=AtomicBool::new(false);
 let reply=|text:&str|llama.reply(&[ChatMessage{role:"user",content:text.into()}],&cancel);
 let first=reply("start").unwrap();
 assert_eq!(first,reply("same server").unwrap());
 let started=Instant::now();
 thread::scope(|scope|{
  scope.spawn(||{thread::sleep(Duration::from_millis(150));cancel.store(true,Ordering::Release);});
  assert!(matches!(reply("wait"),Err(EngineError::Cancelled)));
 });
 assert!(started.elapsed()<Duration::from_secs(3));
 cancel.store(false,Ordering::Release);
 assert_ne!(first,reply("restart").unwrap());
 assert_eq!(fs::read_to_string(marker).unwrap(),"attempt\n");
}


#[cfg(feature="native-http")]
#[test]
fn desktop_router_uses_local_fast_deep_and_fallback_engines_with_same_messages() {
    use soulbot_core::ChatMessage;
    use soulbot_core::engines::{LlamaConfig, LlamaRouter, RoutingCandidate};
    use soulbot_core::routing::{Mode, Tier, requested_tier};
    use std::cell::RefCell;
    let f = Fixture::new();
    let model = f.write("local.gguf", b"fixture");
    let executable = f.executable("router-llama", r#"#!/usr/bin/env python3
import http.server, json, os, sys
args=sys.argv[1:]
def arg(name): return args[args.index(name)+1]
alias=arg('--alias')
class Handler(http.server.BaseHTTPRequestHandler):
 def output(self,status,value):
  data=json.dumps(value).encode()
  self.send_response(status);self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)
 def do_GET(self):
  self.output(200,{'data':[{'id':alias}]})
 def do_POST(self):
  body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  assert body['messages'][0] == {'role':'system','content':'Soul of Teren'}
  assert body['messages'][1] == {'role':'assistant','content':'Prior session reply'}
  assert body['chat_template_kwargs']['enable_thinking'] == (alias in ('deep','broken'))
  if body['messages'][-1]['content']=='Bounded fallback':
   assert body['max_tokens']==96
   if body['stream']: return self.output(400,{})
  else: assert body['max_tokens'] == (1536 if alias in ('deep','broken') else 512)
  if alias == 'broken': return self.output(503,{})
  self.output(200,{'choices':[{'message':{'content':f'{alias}:{os.getpid()}'}}]})
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),Handler).serve_forever()
"#);
    let cancel = AtomicBool::new(false);
    let router = LlamaRouter::default();
    let candidate = |id:&str, tier, minimum_available_bytes| RoutingCandidate { id:id.into(), tier, minimum_available_bytes };
    let pool = [candidate("deep",Tier::Deep,200),candidate("fast",Tier::Fast,100)];
    let resolutions = RefCell::new(Vec::new());
    let ask = |text:&str, candidates:&[RoutingCandidate], memory:u64| {
        let messages = [
            ChatMessage{role:"system",content:"Soul of Teren".into()},
            ChatMessage{role:"assistant",content:"Prior session reply".into()},
            ChatMessage{role:"user",content:text.into()},
        ];
        router.reply(requested_tier(text,Mode::Auto,false),candidates,||memory,|id,_|{
            resolutions.borrow_mut().push(id.to_string());
            Ok(LlamaConfig{executable:executable.clone(),accelerated_executable:None,model:model.clone(),model_id:id.into(),context_size:None,thinking:false})
        },&messages,&cancel)
    };
    let fast = ask("Ciao!",&pool,250).unwrap();
    assert!(fast.starts_with("fast:"));
    assert_eq!(fast, ask("Come va?",&pool,250).unwrap());
    assert!(ask("Ragiona a fondo", &pool,250).unwrap().starts_with("deep:"));
    let broken = [candidate("broken",Tier::Deep,200),candidate("fast",Tier::Fast,100)];
    assert!(ask("Ragiona a fondo", &broken,250).unwrap().starts_with("fast:"));
    assert!(ask("Ragiona a fondo", &pool,150).unwrap().starts_with("fast:"));
    assert_eq!(&*resolutions.borrow(),&["fast","deep","broken","fast"]);
    let messages=[ChatMessage{role:"system",content:"Soul of Teren".into()},ChatMessage{role:"assistant",content:"Prior session reply".into()},ChatMessage{role:"user",content:"Bounded fallback".into()}];
    let mut deltas=Vec::new();
    let bounded=router.reply_stream_bounded(Tier::Fast,&pool,||250,|id,_|Ok(LlamaConfig{executable:executable.clone(),accelerated_executable:None,model:model.clone(),model_id:id.into(),context_size:None,thinking:false}),&messages,&cancel,96,&mut |part|{deltas.push(part.to_owned());Ok(())}).unwrap();
    assert!(bounded.starts_with("fast:"));assert_eq!(deltas,vec![bounded]);
    assert!(ask("Ciao!",&pool[..1],250).is_err());
    cancel.store(true,Ordering::Release);
    assert!(ask("Ragiona a fondo",&pool,250).is_err());
    assert_eq!(resolutions.borrow().len(),4);
}

#[cfg(feature="native-http")]
#[test]
fn warmed_llama_stream_delivers_content_before_completion_and_ignores_hidden_reasoning(){
 use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
 use soulbot_core::ChatMessage;
 let f=Fixture::new();
 let model=f.write("chat model.gguf",b"fixture");
 let marker=f.0.join("first-delta-received");
 let executable=f.executable("streaming-llama",r#"#!/usr/bin/env python3
import http.server,json,sys,time,os
from pathlib import Path
args=sys.argv[1:]
def arg(name): return args[args.index(name)+1]
marker=Path(arg('--model')).parent/'first-delta-received'
class Handler(http.server.BaseHTTPRequestHandler):
 def do_GET(self):
  data=json.dumps({'data':[{'id':arg('--alias')}]}).encode()
  self.send_response(200);self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)
 def do_POST(self):
  body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  assert body['stream'] is True
  assert body['max_tokens']==96
  self.send_response(200);self.send_header('Content-Type','text/event-stream');self.end_headers()
  def emit(value):
   self.wfile.write(('data: '+json.dumps({'choices':[{'delta':value}]})+'\n\n').encode());self.wfile.flush()
  emit({'reasoning_content':'private chain'})
  emit({'content':'First spoken phrase. '})
  for _ in range(100):
   if marker.exists():break
   time.sleep(.01)
  assert marker.exists(), 'client waited for the whole HTTP result'
  emit({'content':'Second phrase.'})
  self.wfile.write(b'data: [DONE]\n\n');self.wfile.flush()
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),Handler).serve_forever()
"#);
 let runtime=LlamaRuntime::new(LlamaConfig{executable,accelerated_executable:None,model,model_id:"stream-fixture".into(),context_size:None,thinking:false}).unwrap();
 let cancel=AtomicBool::new(false);
 runtime.warm(&cancel).unwrap();
 assert!(!marker.exists());
 let mut deltas=vec![];
 let text=runtime.reply_stream_bounded(&[ChatMessage{role:"user",content:"Test".into()}],&cancel,96,&mut |delta|{
   deltas.push(delta.to_owned());
   fs::write(&marker,b"received").unwrap();
   Ok(())
 }).unwrap();
 assert_eq!(deltas,["First spoken phrase. ","Second phrase."]);
 assert_eq!(text,"First spoken phrase. Second phrase.");
}

#[cfg(feature="native-http")]
#[test]
fn authenticated_native_clone_stream_falls_back_before_playback_only(){
 use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
 let f=Fixture::new();
 let model=f.write("tts.gguf",b"fixture");
 let projector=f.write("codec.gguf",b"fixture");
 let source=r#"#!/usr/bin/env python3
import base64,http.server,json,os,sys,time
args=sys.argv[1:]
def arg(k): return args[args.index(k)+1]
assert arg('--host')=='127.0.0.1' and '--mmproj' in args
with open(arg('--api-key-file'), encoding='ascii') as f: token=f.read().strip()
class Handler(http.server.BaseHTTPRequestHandler):
 def auth(self):
  if self.headers.get('Authorization')!='Bearer '+token:
   self.send_error(401);return False
  return True
 def do_GET(self):
  if not self.auth():return
  data=json.dumps({'data':[{'id':arg('--alias')}]}).encode()
  self.send_response(200);self.send_header('Content-Length',str(len(data)));self.end_headers();self.wfile.write(data)
 def do_POST(self):
  if not self.auth():return
  assert self.path=='/v1/audio/speech'
  v=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  assert v['lang']=='it' and v['input']=='Ciao, Soulbot!' and v['response_format']=='pcm' and v['stream_format']=='audio'
  assert base64.b64decode(v['speaker_ref_b64']).startswith(b'RIFF')
  assert v['speaker_ref_text']=='Synthetic reference.'
  assert v['seed']==42 and 192<=v['n_predict']<=1024
  if 'gpu' in sys.argv[0]:
   self.send_error(500);return
  self.send_response(200);self.send_header('Content-Type','audio/pcm;rate=24000;encoding=signed-int;bits=16');self.send_header('Content-Length','9600');self.end_headers()
  for i in [3,4797,4800]:
   self.wfile.write(b'\x11'*i);self.wfile.flush();time.sleep(.01)
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),Handler).serve_forever()
"#;
 let cpu=f.executable("fake-cpu",source);
 let gpu=f.executable("fake-gpu",source);
 let config=LlamaConfig{executable:cpu,accelerated_executable:Some(gpu),model,model_id:"tts-fixture".into(),context_size:Some(4096),thinking:false};
 let runtime=LlamaRuntime::new_audio(config,projector).unwrap();
 let mut wav=wave();
 let samples=3*16000*2;
 wav.resize(44+samples,1);
 wav[4..8].copy_from_slice(&((36+samples) as u32).to_le_bytes());
 wav[40..44].copy_from_slice(&(samples as u32).to_le_bytes());
 let cancel=AtomicBool::new(false);
 let mut pcm=Vec::new();
 runtime.synthesize_clone_audio_stream("Ciao, Soulbot!",Some("it"),&wav,Some("Synthetic reference."),&cancel,&mut |part|{
  let fmt=soulbot_core::validate_wave(part).unwrap();assert_eq!(fmt.sample_rate,24000);assert_eq!(fmt.channels,1);
  pcm.extend_from_slice(&part[44..]);Ok(())
 }).unwrap();
 assert_eq!(pcm,vec![0x11;9600]);
 assert!(!runtime.is_accelerated());
}
