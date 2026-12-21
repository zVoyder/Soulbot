import test from 'node:test';
import assert from 'node:assert/strict';
import {DesktopTalk,assertWav,type ChatMessage,type TalkRuntime,type TalkStatus} from '../src/desktop-talk.ts';
function wav(){
 const b=Buffer.alloc(64);
 b.write('RIFF',0);b.writeUInt32LE(56,4);b.write('WAVEfmt ',8);
 b.writeUInt32LE(16,16);b.writeUInt16LE(1,20);b.writeUInt16LE(1,22);b.writeUInt32LE(16000,24);b.writeUInt32LE(32000,28);b.writeUInt16LE(2,32);b.writeUInt16LE(16,34);
 b.write('data',36);b.writeUInt32LE(20,40);return b;
}
test('desktop Talk starts lazily and returns an attributed transcript and playable WAV, with no Discord',async()=>{
 const log:TalkStatus[]=[];let starts=0,closes=0;let sent:readonly ChatMessage[]=[];
 const engine:TalkRuntime={transcribe:async()=> 'Ciao Mario',reply:async m=>{sent=m;return 'Ciao Denis';},synthesize:async()=>wav(),close:()=>closes++};
 const talk=new DesktopTalk({runtime:()=>{starts++;return engine;},notify:s=>log.push(s),soul:()=> 'You are Mario.'});
 assert.equal(starts,0);
 const result=await talk.talk({requestId:'one',wav:wav()});
 assert.equal(starts,1);assert.equal(result.transcript,'Ciao Mario');assert.equal(result.reply,'Ciao Denis');assert.equal(assertWav(result.wav).byteLength,64);
 assert.deepEqual(log.map(s=>s.stage),['loading','transcribing','thinking','speaking']);
 assert.deepEqual(sent.map(x=>x.content),['You are Mario.','Ciao Mario']);
 await talk.talk({requestId:'two',wav:wav()});assert.equal(starts,1);assert.equal(sent[2]?.content,'Ciao Denis');
 talk.stop('one');assert.equal(closes,0);talk.stop('two');assert.equal(closes,1);
});
test('stop aborts active inference and stale completion cannot emit audio',async()=>{
 let finish:(value:string)=>void=()=>{};let captured:AbortSignal|undefined;let plays=0;
 const t=new DesktopTalk({runtime:()=>({transcribe:async(_wav,signal)=>{captured=signal;return new Promise<string>(resolve=>{finish=resolve;});},reply:async()=> 'late',synthesize:async()=>{plays++;return wav();},close(){}}),notify(){}});
 const p=t.talk({requestId:'one',wav:wav()});t.stop('one');assert.equal(captured?.aborted,true);
 finish('late');await assert.rejects(p,{name:'AbortError'});assert.equal(plays,0);
});
test('malformed or unsupported PCM is rejected before the runtime starts',async()=>{
 let called=false; const t=new DesktopTalk({runtime:()=>{called=true;throw Error('unexpected');},notify(){}});
 await assert.rejects(t.talk({requestId:'x',wav:Buffer.alloc(70)}),/WAV/);assert.equal(called,false);
 const b=wav();b.writeUInt32LE(1234,24);assert.throws(()=>assertWav(b),/Unsupported/);
});
test('barge-in cancels the in-flight answer but preserves completed context and warm engines',async()=>{
 let resolveOld:(text:string)=>void=()=>{}; let count=0,closes=0;let sent:readonly ChatMessage[]=[];
 const runtime:TalkRuntime={transcribe:async()=> 'latest request',reply:async m=>{
   sent=m;if(++count===2)return new Promise(resolve=>{resolveOld=resolve});return 'answered';
 },synthesize:async()=>wav(),close:()=>closes++};
 const talk=new DesktopTalk({runtime:()=>runtime,notify(){}});
 await talk.talk({requestId:'first',wav:wav()});
 const stale=talk.talk({requestId:'old',wav:wav()});
 await Promise.resolve();
 talk.interrupt('old');
 const current=talk.talk({requestId:'current',wav:wav()});
 resolveOld('stale');
 await assert.rejects(stale,{name:'AbortError'});
 await current;
 assert.deepEqual(sent.map(x=>x.role),['system','user','assistant','user']);
 assert.equal(closes,0);talk.stop('current');assert.equal(closes,1);
});
