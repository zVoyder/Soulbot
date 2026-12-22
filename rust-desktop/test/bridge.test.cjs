const vm=require('node:vm');
const fs=require('node:fs');
const test=require('node:test');
const assert=require('node:assert/strict');
const {randomUUID}=require('node:crypto');
const path=require('node:path');
const sources=['tauri-bridge.js','renderer.js'].map(file=>fs.readFileSync(path.join(__dirname,'..','web',file),'utf8'));

class Element extends EventTarget {
  value='default'; id=''; textContent=''; dataset={}; children=[]; parentElement={scrollHeight:1};
  replaceChildren(...n){this.children=n}
  get childElementCount(){return this.children.length}
  append(...n){this.children.push(...n)}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
function preview(invoke) {
  const events=new Map(), elements=new Map(), commands=[], calls={mic:0,tracksStopped:false};
  let processor;
  class Audio extends EventTarget {
    async play(){calls.playing=this}
    async setSinkId(id){calls.output=id}
    pause(){this.paused=true}
    removeAttribute(){}
    load(){}
  }
  class Context {
    sampleRate=48000; state='running'; destination={};
    async resume(){}
    async close(){this.state='closed'}
    createMediaStreamSource(){return {connect(){},disconnect(){}}}
    createScriptProcessor(){return processor={connect(){},disconnect(){}}}
    createGain(){return {gain:{},connect(){},disconnect(){}}}
  }
  const track=Object.assign(new EventTarget(),{stop(){calls.tracksStopped=true;}});
  const stream={getTracks:()=>[track],getAudioTracks:()=>[track]};
  const window=Object.assign(new EventTarget(),{
    AudioContext:Context,
    __TAURI__:{
      core:{invoke:(name,body)=>{commands.push([name,body]);return invoke(name,body);}},
      event:{listen:async(name,cb)=>{events.set(name,cb);return ()=>events.delete(name);}},
    },
  });
  const sandbox=vm.createContext({
    window,navigator:{mediaDevices:{
      enumerateDevices:async()=>[{kind:'audiooutput',deviceId:'speaker-test',label:'Speaker'}],
      getUserMedia:async()=>{calls.mic++;return stream;},
    }},
    ArrayBuffer,Uint8Array,DataView,Audio,HTMLMediaElement:Audio,URL,Blob,crypto:{randomUUID},
    document:{getElementById(id){const e=new Element();e.id=id;elements.set(id,e);return e;},createElement(){return new Element();}},
    Option:class{constructor(label,value){this.label=label;this.value=value;}},
    localStorage:{getItem:k=>k.endsWith(':output')?'speaker-test':null,setItem(){}},
  });
  sources.forEach(src=>vm.runInContext(src,sandbox));
  return {commands,elements,events,sandbox,calls,frames(arr,count){
    for(let n=0;n<count;n++) processor.onaudioprocess({inputBuffer:{getChannelData:()=>arr}});
  },start:()=>vm.runInContext('start()',sandbox)};
}

test('rejected Rust lease does not ask the browser for the microphone',async()=>{
  const shell=preview(async name=>{throw Error(name==='capture_begin'?'Engines not configured.':'Unexpected call');});
  await shell.start();
  assert.equal(shell.calls.mic,0);
  assert.equal(shell.elements.get('status-label').textContent,'Error');
  assert.match(shell.elements.get('status-message').textContent,/not configured/);
  assert.deepEqual(shell.commands.map(([name])=>name),['capture_begin']);
});

test('lease, WAV, selected device, barge-in, tray Stop',async()=>{
  let turn=0, finishInterrupt;
  const shell=preview(async (name,body)=>{
    if(name==='capture_begin')return 17;
    if(name==='talk'&&turn++===0)return {transcript:'First words',reply:'First reply',wav:[82,73,70,70]};
    if(name==='talk')return new Promise(()=>{});
    if(name==='talk_interrupt'&&!finishInterrupt) return new Promise(resolve=>{finishInterrupt=resolve;});
  });
  await shell.start();await ticks();
  assert.equal(shell.calls.mic,1);
  const samples=new Float32Array(2048).fill(.08),silence=new Float32Array(2048);
  shell.frames(samples,9);
  assert.deepEqual(shell.commands.map(([name])=>name),['capture_begin']);
  shell.frames(silence,18);await ticks();
  const first=shell.commands.find(([name])=>name==='talk')?.[1];
  assert.equal(first.captureId,17);
  const wav=new DataView(Uint8Array.from(first.wav).buffer);
  assert.equal(wav.getUint32(24,true),16000);
  assert.equal(wav.getUint16(22,true),1);
  assert.equal(wav.getUint32(40,true)+44,wav.byteLength);
  assert.equal(shell.calls.output,'speaker-test');
  assert.equal(shell.elements.get('transcript-list').children.length,2);
  const playback=shell.calls.playing;
  shell.frames(samples,9);
  assert.equal(playback.paused,true);
  shell.frames(silence,18);await ticks();
  assert.ok(shell.commands.some(([name,body])=>name==='talk_interrupt'&&body.captureId===17&&body.requestId===first.requestId));
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,1);
  playback.dispatchEvent(new Event('ended'));
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  finishInterrupt();await ticks();
  const second=shell.commands.filter(([name])=>name==='talk').at(-1)?.[1];
  assert.notEqual(second.requestId,first.requestId);
  shell.events.get('soulbot:stop-listening')({payload:null});await ticks();
  assert.ok(shell.commands.some(([name,body])=>name==='talk_interrupt'&&body.captureId===17&&body.requestId===second.requestId));
  assert.ok(shell.commands.some(([name,body])=>name==='capture_end'&&body.captureId===17));
  assert.equal(shell.calls.tracksStopped,true);
  assert.equal(shell.elements.get('status-label').textContent,'Idle');
});

test('cancelled prompt releases lease that arrives late',async()=>{
  let grant;
  const shell=preview(async name=>name==='capture_begin'?new Promise(resolve=>{grant=resolve}):undefined);
  const started=shell.start();await ticks();
  shell.events.get('soulbot:stop-listening')({payload:null});
  grant(23);await started;
  assert.equal(shell.calls.mic,0);
  assert.ok(shell.commands.some(([name,body])=>name==='capture_end'&&body.captureId===23));
});


test('only completed current playback acknowledges that answer to native Talk',async()=>{
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'Heard',reply:'Reply',wav:[82,73,70,70]};
  });
  await shell.start();await ticks();
  shell.frames(new Float32Array(2048).fill(.08),9);
  shell.frames(new Float32Array(2048),18);await ticks();
  const turn=shell.commands.find(([name])=>name==='talk')[1];
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  const [,payload]=shell.commands.find(([name])=>name==='talk_output_finished');
  assert.equal(payload.requestId,turn.requestId);
  assert.equal(payload.captureId,17);
  assert.ok(!shell.commands.some(([name])=>name==='talk_interrupt'));
});
