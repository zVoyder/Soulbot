import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import test from 'node:test';
import {DesktopTalk,type TalkStatus} from '../src/desktop-talk.ts';
import {LocalRuntime,type LocalRuntimeConfig} from '../src/local-runtime.ts';

function wave() {
 const b=Buffer.alloc(46); b.write('RIFF',0);b.writeUInt32LE(38,4);b.write('WAVEfmt ',8);
 b.writeUInt32LE(16,16);b.writeUInt16LE(1,20);b.writeUInt16LE(1,22);b.writeUInt32LE(16000,24);
 b.writeUInt32LE(32000,28);b.writeUInt16LE(2,32);b.writeUInt16LE(16,34);b.write('data',36);b.writeUInt32LE(2,40);return b;
}
const fixture=`
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile,writeFile} from 'node:fs/promises';
const [name,...args]=process.argv.slice(2);
const arg=(flag)=>args[args.indexOf(flag)+1];
if(name==='whisper'){
 const input=await readFile(arg('-f')); assert.equal(input.toString('ascii',8,12),'WAVE');
 assert.equal(arg('-l'),'it');assert(args.includes('-otxt'));assert(args.includes('-np'));
 if(process.env.SOULBOT_TEST_DELAY==='1') await new Promise(resolve=>setTimeout(resolve,30000));
 await writeFile(arg('-of')+'.txt','Ciao Soulbot!\\n');
}else if(name==='piper'){
 let text='';for await(const chunk of process.stdin)text+=chunk;
 assert.equal(text,process.env.SOULBOT_TEST_INTEGRATED==='1'?'Risposta locale.\\n':'Ciao; $(not a shell) con a capo\\n');
 assert.equal(arg('-m').split(/[\\\\/]/).at(-1),'test model.gguf');
 const bytes=Buffer.from('${wave().toString('base64')}','base64');
 await writeFile(arg('-f'),bytes);
}else{
 assert.equal(arg('--host'),'127.0.0.1');
 assert.equal(arg('--alias'),'test-model');
 const key=(await readFile(arg('--api-key-file'),'utf8')).trim();
 assert.equal(key.length,64);
 const server=createServer(async(req,res)=>{
  assert.equal(req.headers.authorization,'Bearer '+key);
  if(req.url==='/v1/models'){res.end('{"data":[{"id":"test-model"}]}');return;}
  assert.equal(req.url,'/v1/chat/completions');
  let json='';for await(const chunk of req)json+=chunk;
  const body=JSON.parse(json);assert.equal(body.model,'test-model');
  assert.equal(body.stream,false);assert.equal(body.chat_template_kwargs.enable_thinking,false);
  if(process.env.SOULBOT_TEST_INTEGRATED==='1'){
    assert.deepEqual(body.messages,[{role:'system',content:'Sei una voce locale di prova.'},{role:'user',content:'Ciao Soulbot!'}]);
  }else assert.equal(body.messages[0].role,'user');
  if(body.messages[0].content==='wait')return;
  res.setHeader('content-type','application/json');
  res.end(JSON.stringify({choices:[{message:{content:'Risposta locale.'}}]}));
 });
 server.listen(Number(arg('--port')),'127.0.0.1');
}`;
async function prepare(t:{after(cb:()=>void|Promise<void>):void}, options?:{slow?:boolean;badPath?:boolean;integrated?:boolean}) {
 const dir=await mkdtemp(join(tmpdir(),'soulbot-fixture-'));
 const module=join(dir,'fixture.mjs'), model=join(dir,'test model.gguf');
 await Promise.all([writeFile(module,fixture),writeFile(model,'fixture')]);
 const config:LocalRuntimeConfig={whisper:{executable:options?.badPath?'whisper-cli':process.execPath,model,language:'it'},
  piper:{executable:process.execPath,model}, llama:{executable:process.execPath,model,modelId:'test-model'}};
 const calls:string[]=[];
 const runtime=new LocalRuntime(config,{spawn:(bin,args,opts)=>{
  assert.equal(opts.shell,false);assert.equal(opts.windowsHide,true);
  assert.equal((opts.env as NodeJS.ProcessEnv).DISCORD_TOKEN,undefined);assert.equal(bin,process.execPath);
  const engine=args.includes('-otxt')?'whisper':args.includes('-f')?'piper':'llama';
  calls.push(engine);
  return spawn(bin,[module,engine,...args],{...opts,env:{...opts.env,SOULBOT_TEST_DELAY:options?.slow?'1':'0',SOULBOT_TEST_INTEGRATED:options?.integrated?'1':'0'}});
 }});
 t.after(async()=>{runtime.close();await rm(dir,{recursive:true,force:true});});
 return {runtime,calls};
}

test('speech stages use real subprocesses and file arguments, not a shell', async t=>{
 const {runtime,calls}=await prepare(t);
 assert.equal(await runtime.transcribe(wave()),'Ciao Soulbot!');
 const wav=await runtime.synthesize('Ciao; $(not a shell)\ncon a capo');
 assert.deepEqual(Buffer.from(wav),wave());
 assert.deepEqual(calls,['whisper','piper']);
});
test('llama-server is authenticated on loopback and stays warm',async t=>{
 const {runtime,calls}=await prepare(t);
 for(const content of ['first','second']) assert.equal(await runtime.reply([{role:'user',content}]),'Risposta locale.');
 assert.deepEqual(calls,['llama']);
});
test('cancelling speech kills the running child; invalid WAV is rejected before spawn',async t=>{
 const {runtime,calls}=await prepare(t,{slow:true});
 await assert.rejects(runtime.transcribe(Buffer.alloc(10)),/complete RIFF\/WAVE/);
 assert.equal(calls.length,0);
 const control=new AbortController();
 const result=runtime.transcribe(wave(),control.signal);
 const rejected=assert.rejects(result,{name:'AbortError'});
 await new Promise<void>((ok,fail)=>{
   const deadline=Date.now()+1500;
   const untilStarted=()=>calls.length?ok():Date.now()>deadline?fail(new Error('Fixture did not start.')):setTimeout(untilStarted,8);
   untilStarted();
 });
 control.abort();
 await rejected;
 assert.deepEqual(calls,['whisper']);
});
test('a cancelled HTTP generation can be followed by another generation',async t=>{
 const {runtime,calls}=await prepare(t);
 assert.match(await runtime.reply([{role:'user',content:'ready'}]),/locale/);
 const control=new AbortController();
 const blocked=runtime.reply([{role:'user',content:'wait'}],control.signal);
 setTimeout(()=>control.abort(),40);
 await assert.rejects(blocked,{name:'AbortError'});
 assert.match(await runtime.reply([{role:'user',content:'continue'}]),/locale/);
 assert.deepEqual(calls,['llama']);
});
test('nonabsolute engine path fails with a configuration-specific error',async t=>{
 const {runtime,calls}=await prepare(t,{badPath:true});
 await assert.rejects(runtime.transcribe(wave()),/whisper-cli executable must be an absolute local file path/);
 assert.equal(calls.length,0);
});

test('DesktopTalk runs real fixture processes from microphone audio through inferred reply and WAV',async t=>{
 const {runtime,calls}=await prepare(t,{integrated:true});
 const changes:TalkStatus[]=[];
 const talk=new DesktopTalk({runtime:()=>runtime,notify:state=>changes.push(state),soul:()=> 'Sei una voce locale di prova.'});
 const result=await talk.talk({requestId:'fixture-talk',wav:wave()});
 assert.equal(result.transcript,'Ciao Soulbot!');
 assert.equal(result.reply,'Risposta locale.');
 if(!('wav' in result)||result.wav===undefined)assert.fail('Expected synthesized speech.');
 assert.deepEqual(Buffer.from(result.wav),wave());
 assert.deepEqual(calls,['whisper','llama','piper']);
 assert.deepEqual(changes.map(s=>s.stage),['loading','transcribing','thinking','speaking']);
 talk.stop('fixture-talk');
 assert.equal(changes.at(-1)?.stage,'idle');
});

