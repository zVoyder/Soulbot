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
if test "$#" -gt 11; then
 test "${12}" = --prompt
 test "${13}" = 'Souly Rossi, Denis'
fi
printf 'Ciao Soulbot!\n' > "$9.txt"
"#);
 let cancel=AtomicBool::new(false);
 let config=WhisperConfig{executable:whisper,model,language:Some("it".into())};
 assert_eq!(config.transcribe(&wave(),&cancel).unwrap(),"Ciao Soulbot!");
 assert_eq!(config.transcribe_with_hints(&wave(),&["Souly Rossi".into(),"Denis".into(),"@everyone".into()],&cancel).unwrap(),"Ciao Soulbot!");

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

#[cfg(feature="native-http")]
#[test]
fn native_asr_name_context_is_local_multipart_and_language_unchanged(){
    use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
    let f=Fixture::new();let model=f.write("asr.gguf",b"fixture");let projector=f.write("asr-mmproj.gguf",b"fixture");
    let executable=f.executable("fake-asr-hints",r#"#!/usr/bin/env python3
import http.server,json,sys
args=sys.argv[1:]
def arg(k): return args[args.index(k)+1]
with open(arg('--api-key-file')) as f: token=f.read().strip()
class H(http.server.BaseHTTPRequestHandler):
 def out(self,d):
  raw=json.dumps(d).encode();self.send_response(200);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_GET(self):self.out({'data':[{'id':arg('--alias')}]})
 def do_POST(self):
  assert self.path=='/v1/audio/transcriptions'
  assert self.headers['Authorization']=='Bearer '+token
  payload=self.rfile.read(int(self.headers['Content-Length']))
  assert b'name="language"\r\n\r\nit' in payload
  assert b'name="prompt"\r\n\r\nSouly Rossi, Denis' in payload
  assert b'@everyone' not in payload
  self.out({'text':'language Italian<asr_text>Souly, mi senti?'})
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),H).serve_forever()
"#);
    let runtime=LlamaRuntime::new_audio(LlamaConfig{executable,accelerated_executable:None,model,model_id:"asr-fixture".into(),context_size:None,thinking:false},projector).unwrap();
    let result=runtime.transcribe_audio_with_hints(&wave(),Some("it"),&["Souly Rossi".into(),"Denis".into(),"@everyone".into()],&AtomicBool::new(false)).unwrap();
    assert_eq!(result,"Souly, mi senti?");
}

#[cfg(feature="native-http")]
#[test]
fn synthetic_gpu_warmup_is_bounded_and_once_per_resident_process(){
    use soulbot_core::{ChatMessage,engines::{LlamaRuntime,LlamaConfig}};
    let f=Fixture::new();
    let model=f.write("prime.gguf",b"fixture");
    let script=r#"#!/usr/bin/env python3
import http.server,json,sys
from pathlib import Path
args=sys.argv[1:]
def arg(k): return args[args.index(k)+1]
marker=Path(arg('--model')).parent/'prime-count'
class H(http.server.BaseHTTPRequestHandler):
 def out(self,d):
  raw=json.dumps(d).encode();self.send_response(200);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_GET(self):self.out({'data':[{'id':arg('--alias')}]})
 def do_POST(self):
  assert self.path=='/v1/chat/completions'
  p=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  if p['messages'][0]['content'].startswith('Local engine warm-up only.'):
   assert '--n-gpu-layers' in args and p['max_tokens']==3 and p['stream'] is False
   assert p['cache_prompt'] is False and p['chat_template_kwargs']['enable_thinking'] is False
   assert len(p['messages'])==1 and len(p['messages'][0]['content'])<1200
   with marker.open('a') as f:f.write('synthetic\n')
   self.out({'choices':[{'message':{'content':'not a user reply'}}]})
  else:
   assert p['messages'][0]['content']=='Synthetic QA actual turn'
   with marker.open('a') as f:f.write('real\n')
   self.out({'choices':[{'message':{'content':'valid'}}]})
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),H).serve_forever()
"#;
    let exe=f.executable("fake-prime",script);
    let cancel=AtomicBool::new(false);
    let make=|accelerated:bool,thinking:bool|LlamaRuntime::new(LlamaConfig{executable:exe.clone(),accelerated_executable:accelerated.then(||exe.clone()),model:model.clone(),model_id:"prime-fixture".into(),context_size:None,thinking}).unwrap();
    let marker=f.0.join("prime-count");
    let gpu=make(true,false);gpu.warm(&cancel).unwrap();
    assert!(!marker.exists(),"ordinary load-only warmup must not infer");
    gpu.warm_inference(None,&cancel).unwrap();gpu.warm_inference(None,&cancel).unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap(),"synthetic\n");
    let msg=[ChatMessage{role:"user",content:"Synthetic QA actual turn".into()}];
    assert_eq!(gpu.reply(&msg,&cancel).unwrap(),"valid");
    gpu.warm_inference(None,&cancel).unwrap();drop(gpu);
    assert_eq!(fs::read_to_string(&marker).unwrap(),"synthetic\nreal\n");
    let cpu=make(false,false);cpu.warm_inference(None,&cancel).unwrap();drop(cpu);
    let thinking=make(true,true);thinking.warm_inference(None,&cancel).unwrap();drop(thinking);
    assert_eq!(fs::read_to_string(&marker).unwrap(),"synthetic\nreal\n");
    let already_used=make(true,false);assert_eq!(already_used.reply(&msg,&cancel).unwrap(),"valid");
    already_used.warm_inference(None,&cancel).unwrap();drop(already_used);
    assert_eq!(fs::read_to_string(&marker).unwrap(),"synthetic\nreal\nreal\n");
}

#[cfg(feature="native-http")]
#[test]
fn native_asr_warmup_uses_only_short_generated_pcm_and_cancels(){
    use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
    use std::sync::Arc;
    let f=Fixture::new();
    let model=f.write("prime-asr.gguf",b"fixture");
    let projector=f.write("prime-mmproj.gguf",b"fixture");
    let marker=f.0.join("asr-primer");
    let exe=f.executable("fake-prime-asr",r#"#!/usr/bin/env python3
import http.server,json,sys,struct,time,os
from pathlib import Path
args=sys.argv[1:]
def arg(k): return args[args.index(k)+1]
marker=Path(arg('--model')).parent/'asr-primer'
class H(http.server.BaseHTTPRequestHandler):
 def out(self,d):
  raw=json.dumps(d).encode();self.send_response(200);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_GET(self):self.out({'data':[{'id':arg('--alias')}]})
 def do_POST(self):
  assert self.path=='/v1/audio/transcriptions'
  p=self.rfile.read(int(self.headers['Content-Length']))
  assert b'filename="synthetic.wav"' in p and b'name="language"\r\n\r\nit' in p
  start=p.index(b'RIFF');wav=p[start:start+44+15360*2]
  assert struct.unpack_from('<I',wav,24)==(16000,) and struct.unpack_from('<I',wav,40)==(15360*2,)
  assert struct.unpack_from('<H',wav,22)==(1,) and struct.unpack_from('<H',wav,34)==(16,)
  assert any(wav[44:]) and len(wav)==44+15360*2
  with marker.open('a') as f:f.write(str(os.getpid())+'\n')
  if arg('--alias')=='cancel-prime':time.sleep(30)
  self.out({'text':'discard this synthetic result'})
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),H).serve_forever()
"#);
    let make=|id:&str|LlamaRuntime::new_audio(LlamaConfig{executable:exe.clone(),accelerated_executable:Some(exe.clone()),model:model.clone(),model_id:id.into(),context_size:None,thinking:false},projector.clone()).unwrap();
    let cancel=AtomicBool::new(false);
    let asr=make("asr-prime");asr.warm_inference(Some("it"),&cancel).unwrap();asr.warm_inference(Some("it"),&cancel).unwrap();
    assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(),1);drop(asr);
    let asr=make("cancel-prime");let cancel=Arc::new(AtomicBool::new(false));let token=cancel.clone();let seen=marker.clone();
    let interrupter=thread::spawn(move||{
        let start=Instant::now();
        while start.elapsed()<Duration::from_secs(3){
            if fs::read_to_string(&seen).ok().is_some_and(|s|s.lines().count()==2){break;}
            thread::sleep(Duration::from_millis(10));
        }
        token.store(true,Ordering::Release);
    });
    let started=Instant::now();
    assert!(matches!(asr.warm_inference(Some("it"),&cancel),Err(EngineError::Cancelled)));
    interrupter.join().unwrap();assert!(started.elapsed()<Duration::from_secs(4));
    let pid=fs::read_to_string(&marker).unwrap().lines().last().unwrap().to_owned();
    assert!(!PathBuf::from(format!("/proc/{pid}")).exists(),"cancelled synthetic request left the exact fake child running");
}

#[cfg(feature="native-http")]
#[test]
fn synthetic_warmup_transport_error_restores_only_same_model(){
    use soulbot_core::{ChatMessage,engines::{LlamaRuntime,LlamaConfig}};
    let f=Fixture::new();
    let model=f.write("restore.gguf",b"fixture");
    let exe=f.executable("fake-prime-restore",r#"#!/usr/bin/env python3
import http.server,json,sys,os,socket
from pathlib import Path
args=sys.argv[1:]
def arg(k): return args[args.index(k)+1]
base=Path(arg('--model')).parent
with (base/'starts').open('a') as f:f.write(arg('--alias')+':'+str(os.getpid())+'\n')
class H(http.server.BaseHTTPRequestHandler):
 def out(self,status,d):
  raw=json.dumps(d).encode();self.send_response(status);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_GET(self):self.out(200,{'data':[{'id':arg('--alias')}]})
 def do_POST(self):
  p=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  if p['messages'][0]['content'].startswith('Local engine warm-up only.'):
   with (base/'attempts').open('a') as f:f.write(arg('--alias')+'\n')
   if arg('--alias')=='unsupported':
    self.out(400,{})
   else:
    # No response, so the client must treat the request as uncertain and
    # safely retire just this child before restoring load-only readiness.
    self.connection.shutdown(socket.SHUT_RDWR);self.connection.close()
  else:self.out(200,{'choices':[{'message':{'content':str(os.getpid())}}]})
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),H).serve_forever()
"#);
    let cancel=AtomicBool::new(false);
    let make=|id:&str|LlamaRuntime::new(LlamaConfig{executable:exe.clone(),accelerated_executable:Some(exe.clone()),model:model.clone(),model_id:id.into(),context_size:None,thinking:false}).unwrap();
    let unsupported=make("unsupported");unsupported.warm_inference(None,&cancel).unwrap();
    unsupported.warm_inference(None,&cancel).unwrap();drop(unsupported);
    let uncertain=make("uncertain");uncertain.warm_inference(None,&cancel).unwrap();
    uncertain.warm_inference(None,&cancel).unwrap();
    let msg=[ChatMessage{role:"user",content:"Synthetic QA normal turn".into()}];
    let answer=uncertain.reply(&msg,&cancel).unwrap();
    let starts=fs::read_to_string(f.0.join("starts")).unwrap();
    let records=starts.lines().collect::<Vec<_>>();
    assert_eq!(records.len(),3);
    assert!(records[0].starts_with("unsupported:") && records[1].starts_with("uncertain:") && records[2].starts_with("uncertain:"));
    assert_ne!(records[1],records[2]);
    assert!(records[2].ends_with(&answer));
    let old=records[1].split(':').nth(1).unwrap();
    assert!(!PathBuf::from(format!("/proc/{old}")).exists());
    assert_eq!(fs::read_to_string(f.0.join("attempts")).unwrap(),"unsupported\nuncertain\n");
}

#[cfg(feature="native-http")]
#[test]
fn cloned_http_reblocks_without_loss_and_rejects_bad_pcm_before_emission(){
    use soulbot_core::engines::{LlamaRuntime,LlamaConfig};
    let f=Fixture::new();
    let model=f.write("tts.gguf",b"fixture");
    let projector=f.write("codec.gguf",b"fixture");
    let source=r#"#!/usr/bin/env python3
import http.server,json,sys,struct,os
from pathlib import Path
args=sys.argv[1:]
def arg(k):return args[args.index(k)+1]
base=Path(arg('--model')).parent
with (base/'clone-starts').open('a') as f:f.write(Path(sys.argv[0]).name+'\n')
class H(http.server.BaseHTTPRequestHandler):
 def do_GET(self):
  raw=json.dumps({'data':[{'id':arg('--alias')}]}).encode()
  self.send_response(200);self.send_header('Content-Length',str(len(raw)));self.end_headers();self.wfile.write(raw)
 def do_POST(self):
  assert self.path=='/v1/audio/speech'
  v=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  if v['input']=='Repeat':
   pcm=b''.join(struct.pack('<h',101+i)*1920 for i in [0,1,2,3,4]*3)
  elif v['input']=='Long':
   pcm=b''.join(struct.pack('<h',101+i)*1920 for i in range(101))
  elif v['input']=='Tail':
   pcm=b''.join(struct.pack('<h',101+i)*1920 for i in range(100))+struct.pack('<h',201)
  else:
   pcm=bytes((i%251 for i in range(9602)))
  self.send_response(200);self.send_header('Content-Type','audio/pcm;rate=24000;encoding=signed-int;bits=16');self.send_header('Content-Length',str(len(pcm)));self.end_headers()
  # Deliberately awkward odd packet boundaries. HTTP read boundaries are
  # not semantic audio blocks and must not affect guard or reconstruction.
  for i in range(0,len(pcm),1733):
   self.wfile.write(pcm[i:i+1733]);self.wfile.flush()
http.server.HTTPServer(('127.0.0.1',int(arg('--port'))),H).serve_forever()
"#;
    let cpu=f.executable("fake-cpu",source);let gpu=f.executable("fake-gpu",source);
    let r=LlamaRuntime::new_audio(LlamaConfig{executable:cpu,accelerated_executable:Some(gpu),model,model_id:"clone-fixture".into(),context_size:Some(4096),thinking:false},projector).unwrap();
    let mut reference=wave();let samples=3*16000*2;reference.resize(44+samples,1);
    reference[4..8].copy_from_slice(&((36+samples) as u32).to_le_bytes());reference[40..44].copy_from_slice(&(samples as u32).to_le_bytes());
    let cancel=AtomicBool::new(false);
    let run=|text:&str|{
        let mut output=Vec::new();let mut blocks=Vec::new();
        let result=r.synthesize_clone_audio_stream(text,Some("it"),&reference,None,&cancel,&mut |part|{
            let format=soulbot_core::validate_wave(part).unwrap();
            assert_eq!((format.channels,format.sample_rate),(1,24000));
            blocks.push(format.frames);output.extend_from_slice(&part[44..]);Ok(())
        });
        (result,output,blocks)
    };
    let (result,out,blocks)=run("Normal");result.unwrap();
    let expected=(0..9602).map(|i|(i%251) as u8).collect::<Vec<_>>();
    assert_eq!(out,expected);assert_eq!(blocks,vec![1920,1920,961]);
    let (result,out,_)=run("Repeat");
    assert!(matches!(result,Err(EngineError::VoiceOutput(message)) if message=="Repeated voice audio was stopped."));
    assert!(out.len()<15*3840,"repeated rejected block escaped");
    let (result,out,_)=run("Long");
    assert!(matches!(result,Err(EngineError::VoiceOutput(message)) if message.contains("8080 ms generated; 8000 ms limit")));
    assert!(out.len()<=100*3840,"overlong block escaped");
    let (result,out,_)=run("Tail");
    assert!(matches!(result,Err(EngineError::VoiceOutput(message)) if message.contains("8001 ms generated; 8000 ms limit")));
    assert_eq!(out.len(),100*3840,"fractional over-limit tail escaped");
    let (result,out,_)=run("Normal");result.unwrap();assert_eq!(out,expected);
    assert!(fs::read_to_string(f.0.join("clone-starts")).unwrap().lines().all(|n|n=="fake-gpu"),
        "guard rejection incorrectly replayed through CPU");
}
