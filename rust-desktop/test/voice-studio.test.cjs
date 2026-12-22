const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const source=fs.readFileSync(path.join(__dirname,'..','web','voice-studio.js'),'utf8');
const cloneId='clone-'+ 'a'.repeat(32);
class Element extends EventTarget{
  value='';hidden=false;disabled=false;checked=false;textContent='';children=[];dataset={};attrs={};
  replaceChildren(...items){this.children=items;}
  append(...items){this.children.push(...items);}
  setAttribute(key,value){this.attrs[key]=String(value);}
  click(){if(!this.disabled)this.dispatchEvent(new Event('click',{cancelable:true}));}
}
function wave(seconds=5,rate=16000,channels=1){
  const data=seconds*rate*channels*2,buffer=new ArrayBuffer(44+data),view=new DataView(buffer);
  const tag=(at,value)=>[...value].forEach((ch,i)=>view.setUint8(at+i,ch.charCodeAt(0)));
  tag(0,'RIFF');view.setUint32(4,data+36,true);tag(8,'WAVE');tag(12,'fmt ');view.setUint32(16,16,true);
  view.setUint16(20,1,true);view.setUint16(22,channels,true);view.setUint32(24,rate,true);view.setUint32(28,rate*channels*2,true);
  view.setUint16(32,channels*2,true);view.setUint16(34,16,true);tag(36,'data');view.setUint32(40,data,true);
  // Deterministic synthetic speech-like PCM fixture; not a real person's voice.
  for(let i=44;i<44+data;i+=2)view.setInt16(i,i%100<50?1024:-1024,true);
  return buffer;
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(ready=true,recordEnabled=false,denyLease=false){
  const elements=new Map(),calls=[],playbacks=[],blobs=[];let voices=[],available=ready,processor;
  const byId=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const window=Object.assign(new EventTarget(),{confirm:()=>true});
  const snapshot=()=>({available,voices:voices.slice(),message:available?'':'Install Qwen Base first.'});
  window.soulbot={
    voiceStudioSnapshot:async()=>{calls.push(['snapshot']);return snapshot();},
    voiceStudioCreate:async draft=>{calls.push(['create',draft]);voices=[{id:cloneId,name:draft.name}];return snapshot();},
    voiceStudioPreview:async draft=>{calls.push(['preview',draft]);return {wav:new Uint8Array(wave(3))};},
    voiceStudioRemove:async draft=>{calls.push(['remove',draft]);voices=[];return snapshot();},
  };
  if(recordEnabled){
    window.soulbot.armVoiceStudioCapture=async()=>{calls.push(['arm-record']);if(denyLease)throw Error('Microphone lease denied.');};
    window.soulbot.disarmVoiceStudioCapture=async()=>{calls.push(['disarm-record']);};
  }
  const track=Object.assign(new EventTarget(),{stop(){calls.push(['track-stop']);}});
  const stream={getTracks:()=>[track],getAudioTracks:()=>[track]};
  class Context{
    sampleRate=48000;state='running';destination={};
    async resume(){}
    async close(){this.state='closed';}
    createMediaStreamSource(){return {connect(){},disconnect(){}};}
    createScriptProcessor(){return processor={connect(){},disconnect(){}};}
    createGain(){return {gain:{},connect(){},disconnect(){}};}
  }
  window.AudioContext=Context;
  const navigator={mediaDevices:{getUserMedia:async()=>{calls.push(['mic']);return stream;}}};
  class Audio extends EventTarget{
    constructor(uri){super();this.uri=uri;}
    async play(){playbacks.push(this);}
    pause(){this.paused=true;}
    removeAttribute(){}
    load(){}
  }
  const document={getElementById:byId,createElement:()=>new Element()};
  vm.runInNewContext(source,{window,document,navigator,Event,CustomEvent,ArrayBuffer,Uint8Array,DataView,Float32Array,Blob,Audio,URL:{createObjectURL(blob){blobs.push(blob);return 'blob:fixture';},revokeObjectURL(){}}});
  const page=screen=>window.dispatchEvent(new CustomEvent('soulbot:workspace-page',{detail:{screen}}));
  page('voices');await ticks();
  return {byId,window,calls,playbacks,blobs,page,ready(next){available=next;},frames(count){for(let i=0;i<count;i++)processor.onaudioprocess?.({inputBuffer:{getChannelData:()=>new Float32Array(2048).fill(.1)}});},file(buffer,name='reference.wav'){
    byId('studio-reference-file').files=[{name,size:buffer.byteLength,arrayBuffer:async()=>buffer}];
    byId('studio-reference-file').dispatchEvent(new Event('change'));
  }};
}
test('Voice Studio gates creation until the local Base package is installed',async()=>{
  const shell=await build(false),el=shell.byId;
  assert.equal(el('studio-create-fields').disabled,true);
  assert.match(el('voice-studio-engine').textContent,/Install Qwen Base/);
  el('studio-create-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.ok(!shell.calls.some(([op])=>op==='create'));
  let packages=false;shell.window.addEventListener('soulbot:open-packages',()=>{packages=true;});
  el('voice-studio-packages').click();assert.equal(packages,true);
  shell.page('models');shell.ready(true);shell.page('voices');await ticks();
  assert.equal(el('studio-create-fields').disabled,false);
});
test('valid PCM sample and explicit consent required; clone preview and deletion are local and explicit',async()=>{
  const shell=await build(),el=shell.byId;
  shell.file(wave(5,24000,2));await ticks();
  assert.match(el('voice-studio-feedback').textContent,/mono/);
  shell.file(wave(2));await ticks();
  assert.match(el('voice-studio-feedback').textContent,/3 and 30/);
  shell.file(wave(5,24000));await ticks();
  assert.match(el('studio-reference-summary').textContent,/5.0 s · 24 kHz/);
  el('studio-voice-name').value='My voice';
  el('studio-reference-transcript').value='A synthetic reference phrase.';
  el('studio-create-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.ok(!shell.calls.some(([op])=>op==='create'));
  el('studio-voice-consent').checked=true;
  el('studio-voice-consent').dispatchEvent(new Event('input'));
  el('studio-create-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  const [,draft]=shell.calls.find(([op])=>op==='create');
  assert.equal(draft.name,'My voice');assert.equal(draft.consent,true);assert.equal(draft.transcript,'A synthetic reference phrase.');
  assert.ok(draft.wav instanceof Uint8Array);
  assert.equal(el('studio-voice-consent').checked,false);
  assert.equal(el('studio-preview-name').textContent,'My voice');
  el('studio-preview-text').value='Hello from my local clone.';
  el('studio-preview-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.equal(shell.playbacks.length,1);
  const [,request]=shell.calls.find(([op])=>op==='preview');assert.equal(request.id,cloneId);
  shell.page('talk');assert.equal(shell.playbacks[0].paused,true);
  shell.page('voices');await ticks();
  const row=el('studio-voice-list').children[0];
  shell.window.confirm=()=>false;row.children[1].click();await ticks();
  assert.ok(!shell.calls.some(([op])=>op==='remove'));
  shell.window.confirm=()=>true;row.children[1].click();await ticks();
  assert.ok(shell.calls.some(([op,body])=>op==='remove'&&body.id===cloneId));
  assert.equal(el('studio-voice-list').children.length,0);
});

test('explicit recording uses dedicated lease before microphone, PCM mono resample, prompt and local cleanup',async()=>{
  const shell=await build(true,true),el=shell.byId;
  assert.equal(el('studio-record-start').disabled,true);
  el('studio-record-language').value='it';el('studio-record-language').dispatchEvent(new Event('change'));
  assert.match(el('studio-record-prompt').textContent,/Ogni mattina/);
  el('studio-voice-consent').checked=true;el('studio-voice-consent').dispatchEvent(new Event('input'));
  assert.equal(el('studio-record-start').disabled,false);
  el('studio-record-start').click();await ticks();
  const arm=shell.calls.findIndex(([op])=>op==='arm-record'),mic=shell.calls.findIndex(([op])=>op==='mic');
  assert.ok(arm>=0&&mic>arm);
  shell.frames(125); // 5.33 seconds
  assert.match(el('studio-record-timer').textContent,/00:05/);
  el('studio-record-stop').click();await ticks();
  assert.ok(shell.calls.some(([op])=>op==='track-stop'));
  assert.ok(shell.calls.some(([op])=>op==='disarm-record'));
  assert.match(el('studio-reference-summary').textContent,/Recorded reference · 5.3 s · 16 kHz/);
  assert.match(el('studio-reference-transcript').value,/Ogni mattina/);
  el('studio-voice-name').value='My recorded voice';
  el('studio-create-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  const [,draft]=shell.calls.find(([op])=>op==='create');
  const wav=new DataView(draft.wav.buffer,draft.wav.byteOffset,draft.wav.byteLength);
  assert.equal(wav.getUint16(22,true),1);assert.equal(wav.getUint32(24,true),16000);assert.equal(wav.getUint16(34,true),16);
  assert.ok(!shell.calls.some(([op])=>op==='talk'));
});
test('recording stops when leaving Voice Studio; denied dedicated lease never requests microphone',async()=>{
  const shell=await build(true,true),el=shell.byId;
  el('studio-voice-consent').checked=true;el('studio-voice-consent').dispatchEvent(new Event('input'));
  el('studio-record-start').click();await ticks();shell.frames(20);shell.page('talk');await ticks();
  assert.ok(shell.calls.some(([op])=>op==='track-stop'));assert.ok(shell.calls.some(([op])=>op==='disarm-record'));
  assert.equal(el('studio-reference-summary').textContent,'No file selected.');
  const denied=await build(true,true,true),d=denied.byId;
  d('studio-voice-consent').checked=true;d('studio-voice-consent').dispatchEvent(new Event('input'));
  d('studio-record-start').click();await ticks();
  assert.ok(!denied.calls.some(([op])=>op==='mic'));
  assert.match(d('voice-studio-feedback').textContent,/lease denied/);
});
