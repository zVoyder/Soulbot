const vm=require('node:vm');
const fs=require('node:fs');
const test=require('node:test');
const assert=require('node:assert/strict');
const {randomUUID}=require('node:crypto');
const path=require('node:path');
const sources=['tauri-bridge.js','renderer.js'].map(file=>fs.readFileSync(path.join(__dirname,'..','web',file),'utf8'));

class Element extends EventTarget {
  value='default'; id=''; _text=''; dataset={}; children=[]; parentElement={scrollHeight:1};
  get textContent(){return this.children.length?this.children.map(n=>n.textContent??String(n)).join(''):this._text;}
  set textContent(value){this._text=String(value??'');this.children=[];}
  attrs={};style={setProperty(){}};
  setAttribute(key,value){this.attrs[key]=String(value);}
  replaceChildren(...n){this.children=n;this._text='';}
  get childElementCount(){return this.children.length}
  append(...n){this.children.push(...n)}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
// A periodic voiced fixture, not DC (which is deliberately rejected by VAD).
// 187.5 Hz at 48 kHz is a 256-sample period, exact for both 512 and 2048 frames.
const voicedSamples=(length,rms)=>Float32Array.from({length},(_,i)=>rms*Math.sqrt(2/1.09)*(Math.sin(2*Math.PI*i/256)+.3*Math.sin(4*Math.PI*i/256)));

function preview(invoke, sidebarStored=null, cueSupport=false, legacySpeechLanguage=null, identity=null, pcmSupport=false, companionSupport=false,greetingSupport=false,semanticSupport=false) {
  const events=new Map(), elements=new Map(), commands=[], calls={mic:0,tracksStopped:false};
  let processor, elapsed=0, animationFrame=0, width=1000, timerSeq=0;
  const timers=new Map();
  function advance(ms){elapsed+=ms;let ready;do{ready=[...timers.entries()].filter(([,timer])=>timer.at<=elapsed);for(const [id,timer] of ready){if(timers.delete(id))timer.callback();}}while(ready.length);}
  const stored=new Map();if(sidebarStored)stored.set("soulbot:sidebar",sidebarStored);if(legacySpeechLanguage)stored.set("soulbot:speech-language",legacySpeechLanguage);
  const animationCallbacks=new Map();
  class Audio extends EventTarget {
    constructor(uri){super();this.uri=uri;}
    async play(){calls.playing=this;(calls.played||=[]).push(this);}
    async setSinkId(id){calls.output=id}
    captureStream(){return {getAudioTracks:()=>[{}]}}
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
    createAnalyser(){return {fftSize:1024,connect(){},disconnect(){},getFloatTimeDomainData(data){data.fill(.12)}}}
  }
  if(cueSupport){
    Context.prototype.currentTime=0;
    Context.prototype.createGain=function(){
      return {gain:{value:0,setValueAtTime(){},exponentialRampToValueAtTime(){}},connect(){},disconnect(){}};
    };
    Context.prototype.createOscillator=function(){
      const note={frequency:0,at:0,stopAt:0};
      (calls.cueNotes||=[]).push(note);
      return {frequency:{setValueAtTime(freq){note.frequency=freq;}},connect(){},disconnect(){},start(at){note.at=at;},stop(at){note.stopAt=at;}};
    };
  }
  if(pcmSupport){
    Object.defineProperty(Context.prototype,'currentTime',{get(){return elapsed/1000;}});
    Context.prototype.setSinkId=async function(id){calls.output=id;};
    Context.prototype.createBuffer=function(channels,frames,rate){
      const samples=Array.from({length:channels},()=>new Float32Array(frames));
      return {duration:frames/rate,getChannelData:i=>samples[i]};
    };
    Context.prototype.createBufferSource=function(){
      const node={connect(){},disconnect(){},start(when){this.when=when;(calls.scheduled||=[]).push(this);},stop(){this.stopped=true;}};
      return node;
    };
  }
  const track=Object.assign(new EventTarget(),{enabled:true,stop(){calls.tracksStopped=true;}});
  calls.track=track;
  const stream={getTracks:()=>[track],getAudioTracks:()=>[track]};
  const window=Object.assign(new EventTarget(),{
    AudioContext:Context,
    matchMedia:query=>({matches:query.includes('prefers-reduced-motion')?false:width<=Number(query.match(/(\d+)px/)[1])}),
    __TAURI__:{
      core:{invoke:(name,body)=>{if(name==="local_identity"){calls.identity=(calls.identity||0)+1;return Promise.resolve(identity);}commands.push([name,body]);return invoke(name,body);}},
      event:{listen:async(name,cb)=>{events.set(name,cb);return ()=>events.delete(name);}},
    },
  });
  const sandbox=vm.createContext({
    window,Event,navigator:{mediaDevices:{
      enumerateDevices:async()=>[{kind:'audiooutput',deviceId:'speaker-test',label:'Speaker'}],
      getUserMedia:async constraints=>{calls.mic++;calls.micConstraints=constraints;return stream;},
    }},
    ArrayBuffer,Uint8Array,DataView,Audio,HTMLMediaElement:Audio,URL,Blob,crypto:{randomUUID},performance:{now:()=>elapsed},
    requestAnimationFrame:callback=>{const id=++animationFrame;animationCallbacks.set(id,callback);return id;},
    cancelAnimationFrame:id=>animationCallbacks.delete(id),
    setTimeout:(callback,delay)=>{const id=++timerSeq;timers.set(id,{callback,at:elapsed+delay});return id;},
    clearTimeout:id=>timers.delete(id),
    document:{getElementById(id){const e=new Element();e.id=id;elements.set(id,e);return e;},createElement(){return new Element();}},
    Option:class{constructor(label,value){this.label=label;this.value=value;}},
    localStorage:{getItem:k=>k.endsWith(':output')?'speaker-test':stored.get(k)||null,setItem(k,v){stored.set(k,v)}},
  });
  vm.runInContext(sources[0],sandbox);
  // Existing capture tests also cover the previous native API (no prewarm).
  if(!companionSupport)window.soulbot={...window.soulbot,companionPrepare:undefined,companionCancel:undefined};
  if(!greetingSupport)window.soulbot={...window.soulbot,companionGreet:undefined};
  if(!semanticSupport)window.soulbot={...window.soulbot,probeInterruption:undefined};
  vm.runInContext(sources[1],sandbox);
  return {commands,elements,events,window,sandbox,calls,stored,advance,resize(next){width=next;window.dispatchEvent(new Event('resize'));},animate(){const pending=[...animationCallbacks.values()];animationCallbacks.clear();pending.forEach(cb=>cb());},frames(arr,count){
    for(let n=0;n<count;n++) { elapsed += arr.length / 48; processor.onaudioprocess({inputBuffer:{getChannelData:()=>arr}}); }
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

test('last voice error remains in session details when capture returns to listening',()=>{
  const shell=preview(async()=>null);
  vm.runInContext("show('error','Voice synthesis exceeded the expected phrase duration.');show('listening','Listening again.')",shell.sandbox);
  const error=shell.elements.get('last-voice-error');
  assert.equal(error.hidden,false);
  assert.match(error.textContent,/Voice synthesis exceeded the expected phrase duration/);
  assert.equal(shell.elements.get('status-message').textContent,'Listening again.');
  assert.equal(shell.elements.get('talk-advanced').open,true);
  assert.equal([...shell.stored].some(([key])=>/voice.error/i.test(key)),false);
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
  const samples=voicedSamples(2048,.08),silence=new Float32Array(2048);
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
  shell.frames(voicedSamples(2048,.08),9);
  shell.frames(new Float32Array(2048),18);await ticks();
  const turn=shell.commands.find(([name])=>name==='talk')[1];
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  const [,payload]=shell.commands.find(([name])=>name==='talk_output_finished');
  assert.equal(payload.requestId,turn.requestId);
  assert.equal(payload.captureId,17);
  assert.ok(!shell.commands.some(([name])=>name==='talk_interrupt'));
});


test('short pause remains one utterance and first-audio latency is measured only on playback',async()=>{
  let finish;
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(resolve=>{finish=resolve;});
  });
  await shell.start();await ticks();
  const speech=voicedSamples(512,.04),silence=new Float32Array(512);
  shell.frames(speech,40);
  shell.frames(silence,38); // ~405 ms hesitation
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,0);
  shell.frames(speech,30);
  shell.frames(silence,76);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,1);
  const wav=Uint8Array.from(shell.commands.find(([name])=>name==='talk')[1].wav);
  assert.ok((wav.length-44)/32000 < 1.5, 'trim excess endpoint buffer before ASR');
  finish({transcript:'One continued thought',reply:'Reply',wav:[82,73,70,70]});await ticks();
  assert.doesNotMatch(shell.elements.get('status-message').textContent,/First audio/);
  shell.calls.playing.dispatchEvent(new Event('playing'));
  assert.match(shell.elements.get('status-message').textContent,/First audio 0\.81 s after speech/);
});

test('one frame of background noise cannot interrupt playback',async()=>{
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'One',reply:'Reply',wav:[82,73,70,70]};
  });
  await shell.start();await ticks();
  const speech=voicedSamples(512,.08),silence=new Float32Array(512);
  shell.frames(speech,30);shell.frames(silence,68);await ticks();
  assert.ok(shell.calls.playing);
  shell.frames(speech,1);shell.frames(silence,30);
  assert.notEqual(shell.calls.playing.paused,true);
  assert.ok(!shell.commands.some(([name])=>name==='talk_interrupt'));
  shell.frames(speech,16);await ticks();
  assert.equal(shell.calls.playing.paused,true);
  assert.ok(shell.commands.some(([name])=>name==='talk_interrupt'));
});

test('streaming starts before the result, preserves ordering and ignores stale chunks on interruption',async()=>{
  let finish;
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(resolve=>{finish=resolve;});
  });
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.08),40);
  shell.frames(new Float32Array(512),76);await ticks();
  const {requestId}=shell.commands.find(([name])=>name==='talk')[1];
  const chunk=sequence=>shell.events.get('soulbot:audio-chunk')({payload:{requestId,sequence,wav:[82,73,70,70]}});
  chunk(1);await ticks();
  assert.equal(shell.calls.playing,undefined);
  chunk(0);await ticks();
  const first=shell.calls.playing;
  assert.ok(first);
  first.dispatchEvent(new Event('playing'));
  first.dispatchEvent(new Event('ended'));await ticks();
  const second=shell.calls.playing;
  assert.notEqual(first,second);
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  shell.frames(voicedSamples(512,.08),20);await ticks();
  assert.equal(second.paused,true);
  chunk(2);await ticks();
  finish({transcript:'Test',reply:'Late old reply',wav:[],chunks:3});await ticks();
  assert.equal(shell.calls.playing,second);
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  assert.ok(shell.commands.some(([name])=>name==='talk_interrupt'));
});

test('stream acknowledgement waits for all chunks and native completion',async()=>{
  let finish;
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(resolve=>{finish=resolve;});
  });
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.08),35);
  shell.frames(new Float32Array(512),70);await ticks();
  const {requestId}=shell.commands.find(([name])=>name==='talk')[1];
  const chunk=sequence=>shell.events.get('soulbot:audio-chunk')({payload:{requestId,sequence,wav:[82,73,70,70]}});
  chunk(0);await ticks();
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  assert.ok(!shell.commands.some(([name])=>name==='talk_output_finished'));
  finish({transcript:'Test',reply:'Both parts',wav:[],chunks:2});await ticks();
  chunk(1);await ticks();
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  assert.ok(shell.commands.some(([name])=>name==='talk_output_finished'));
});

test('a longer question is not cut off at the former twelve-second limit',async()=>{
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(()=>{});
  });
  await shell.start();await ticks();
  const speech=voicedSamples(2048,.045),silence=new Float32Array(2048);
  shell.frames(speech,330); // 14.08 seconds
  assert.ok(!shell.commands.some(([name])=>name==='talk'));
  shell.frames(silence,24);await ticks();
  const [name,body]=shell.commands.find(([name])=>name==='talk');
  assert.equal(name,'talk');
  assert.ok(body.wav.length > 384044);
  assert.ok(body.wav.length <= 960044);
});

test('a just-ended hesitation resumes the same utterance while recognition is still pending',async()=>{
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(()=>{});
  });
  await shell.start();await ticks();
  const speech=voicedSamples(512,.08),silence=new Float32Array(512);
  shell.frames(speech,38);shell.frames(silence,63);await ticks();
  const first=shell.commands.find(([name])=>name==='talk')[1];
  shell.frames(speech,38);shell.frames(silence,90);await ticks();
  const second=shell.commands.filter(([name])=>name==='talk').at(-1)[1];
  assert.notEqual(first.requestId,second.requestId);
  assert.ok(second.wav.length>first.wav.length*1.35);
  assert.ok(shell.commands.some(([name,body])=>name==='talk_interrupt'&&body.requestId===first.requestId));
});


test('voice presence follows microphone RMS, mute, actual playback and idle state',async()=>{
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'Test',reply:'Hello',wav:[82,73,70,70]};
  });
  const el=shell.elements;
  assert.equal(el.get('talk-stage').dataset.stage,'idle');
  assert.equal(el.get('voice-orb').dataset.level,'0.000');
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.10),3);
  assert.ok(Number(el.get('voice-orb').dataset.level)>.25);
  el.get('mute-mic').dispatchEvent(new Event('click'));
  assert.equal(shell.calls.track.enabled,false);
  assert.equal(el.get('mute-mic').attrs['aria-pressed'],'true');
  assert.match(el.get('mute-mic').title,/Microphone muted/);
  assert.equal(el.get('talk-stage').dataset.stage,'muted');
  assert.equal(el.get('voice-orb').dataset.level,'0.000');
  shell.frames(voicedSamples(512,.10),80);
  shell.frames(new Float32Array(512),90);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,0);
  el.get('mute-mic').dispatchEvent(new Event('click'));
  assert.equal(shell.calls.track.enabled,true);
  assert.equal(el.get('mute-mic').attrs['aria-pressed'],'false');
  assert.match(el.get('mute-mic').title,/Microphone active/);
  shell.frames(voicedSamples(512,.08),40);
  shell.frames(new Float32Array(512),76);await ticks();
  assert.ok(shell.calls.playing);
  assert.equal(el.get('voice-orb').dataset.level,'0.000');
  shell.animate();assert.equal(el.get('voice-orb').dataset.level,'0.000'); // no actual playing event, no meter
  shell.calls.playing.dispatchEvent(new Event('playing'));
  shell.animate();
  assert.ok(Number(el.get('voice-orb').dataset.level)>.2);
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  assert.equal(el.get('voice-orb').dataset.level,'0.000');
  shell.events.get('soulbot:stop-listening')({payload:null});await ticks();
  assert.equal(el.get('talk-stage').dataset.stage,'idle');
  assert.equal(el.get('voice-orb').dataset.level,'0.000');
});
test('captions are always visible without opening the microphone',()=>{
  const shell=preview(async()=>undefined),el=shell.elements;
  assert.equal(el.get('talk-captions-panel').hidden,false);
  assert.equal(el.get('talk-stage').dataset.captions,'true');
  assert.equal(shell.calls.mic,0);
});
test('one call button starts capture and ends it without restarting on the same click',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:undefined),el=shell.elements;
  el.get('talk').dispatchEvent(new Event('click'));await ticks();
  assert.equal(el.get('talk').dataset.callActive,'true');
  assert.equal(el.get('talk').attrs['aria-label'],'End call');
  el.get('talk').dispatchEvent(new Event('click'));await ticks();
  assert.equal(el.get('talk').dataset.callActive,'false');
  assert.equal(el.get('talk').attrs['aria-label'],'Start call');
  assert.equal(shell.calls.mic,1);
  assert.equal(shell.calls.tracksStopped,true);
});
test('PCM fallback meters actual 16-bit sample amplitudes without modifying playback routing',()=>{
  const shell=preview(async()=>undefined);
  const rms=vm.runInContext('pcmEnvelope(wavFromChunks([new Float32Array(2048).fill(.25)],16000))(0)',shell.sandbox);
  assert.ok(Math.abs(rms-.25)<.001);
  assert.equal(vm.runInContext('pcmEnvelope(new Uint8Array([1,2,3]))',shell.sandbox),null);
});

test('sidebar follows only window width and ignores the obsolete manual collapsed preference',()=>{
  const shell=preview(async()=>undefined,'collapsed'),root=shell.elements.get('workspace-shell');
  assert.equal(root.dataset.navMode,'expanded');
  shell.resize(760);assert.equal(root.dataset.navMode,'collapsed');
  shell.resize(390);assert.equal(root.dataset.navMode,'collapsed');
  shell.resize(761);assert.equal(root.dataset.navMode,'expanded');
  shell.resize(1200);assert.equal(root.dataset.navMode,'expanded');
  assert.equal(shell.stored.get('soulbot:sidebar'),'collapsed');
  assert.equal(shell.elements.has('sidebar-toggle'),false);
});

test('interim captions use real bounded audio; throttle, final cancellation and stale results',async()=>{
  let pending=[],cancelDone;
  const shell=preview(async (name,body)=>{
    if(name==='capture_begin')return 17;
    if(name==='caption_preview')return new Promise(resolve=>pending.push({body,resolve}));
    if(name==='caption_cancel_preview')return new Promise(resolve=>{cancelDone=resolve;});
    if(name==='talk')return {transcript:'Final spoken sentence.',reply:'Reply',wav:[]};
  });
  await shell.start();await ticks();
  const speech=voicedSamples(512,.08),silence=new Float32Array(512);
  shell.frames(speech,350);await ticks();
  assert.equal(pending.length,1); // always-on captions
  assert.equal(pending.length,1);
  assert.equal(pending[0].body.captureId,17);
  assert.ok(pending[0].body.wav.length>2*16000*2&&pending[0].body.wav.length<=44+8*16000*2);
  shell.frames(speech,310);await ticks();
  assert.equal(pending.length,1); // no overlap, even after throttle interval
  pending[0].resolve({requestId:pending[0].body.requestId,transcript:'Real preliminary phrase'});await ticks();
  assert.match(shell.elements.get('live-caption-speaker').textContent,/Interim/);
  assert.equal(shell.elements.get('live-caption-text').textContent,'Real preliminary phrase');
  assert.equal(shell.elements.get('transcript-list').children.length,0); // never final archive/caption
  shell.frames(speech,2);await ticks();
  assert.equal(pending.length,2);
  shell.frames(speech,160);await ticks();
  assert.equal(pending.length,2);
  shell.frames(silence,100);await ticks();
  assert.ok(shell.commands.some(([cmd])=>cmd==='caption_cancel_preview'));
  assert.ok(!shell.commands.some(([cmd])=>cmd==='talk'));
  pending[1].resolve({requestId:pending[1].body.requestId,transcript:'Late interim'});await ticks();
  assert.notEqual(shell.elements.get('live-caption-text').textContent,'Late interim');
  cancelDone();await ticks();await ticks();
  assert.ok(shell.commands.some(([cmd])=>cmd==='talk'));
  assert.equal(shell.elements.get('transcript-list').children.length,2);
  assert.notEqual(shell.elements.get('live-caption-speaker').textContent,'Interim · not saved');
});

test('muting cancels preview and stale data never becomes a final transcript',async()=>{
  let pending;
  const shell=preview(async(name,body)=>{
    if(name==='capture_begin')return 17;
    if(name==='caption_preview')return new Promise(resolve=>{pending={body,resolve};});
  });
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.08),300);await ticks();
  assert.ok(pending);
  shell.elements.get('mute-mic').dispatchEvent(new Event('click'));await ticks();
  assert.ok(shell.commands.some(([cmd])=>cmd==='caption_cancel_preview'));
  pending.resolve({requestId:pending.body.requestId,transcript:'Do not show this'});await ticks();
  assert.notEqual(shell.elements.get('live-caption-text').textContent,'Do not show this');
  assert.equal(shell.elements.get('transcript-list').children.length,0);
  assert.equal(shell.calls.track.enabled,false);
});

test('Windows identity is displayed read-only without saving or starting capture',async()=>{
  const shell=preview(async()=>undefined,null,false,null,{displayName:'Fixture Account',avatarDataUrl:null}),el=shell.elements;
  await ticks();
  assert.equal(el.get('local-profile-name').textContent,'Fixture Account');
  assert.equal(el.get('local-profile-avatar').textContent,'FA');
  assert.equal(shell.calls.identity,1);
  assert.equal(shell.stored.has('soulbot:owner-display-name'),false);
  assert.equal(shell.commands.length,0);
  assert.equal(shell.calls.mic,0);
});
test('account photo only accepts bounded embedded PNG; invalid URI falls back to initials',async()=>{
  const good=preview(async()=>undefined,null,false,null,{displayName:'Fixture Account',avatarDataUrl:'data:image/png;base64,AAAA'});await ticks();
  assert.equal(good.elements.get('local-profile-avatar').children[0].src,'data:image/png;base64,AAAA');
  const bad=preview(async()=>undefined,null,false,null,{displayName:'Fixture Account',avatarDataUrl:'https://example.test/avatar.png'});await ticks();
  assert.equal(bad.elements.get('local-profile-avatar').children.length,0);
  assert.equal(bad.elements.get('local-profile-avatar').textContent,'FA');
  assert.equal(bad.calls.mic,0);
});

function pcmPacket(seconds, sample=100, rate=24000) {
  const size=Math.round(seconds*rate)*2, buffer=new ArrayBuffer(44+size),view=new DataView(buffer);
  const tag=(offset,text)=>[...text].forEach((letter,i)=>view.setUint8(offset+i,letter.charCodeAt(0)));
  tag(0,'RIFF');view.setUint32(4,36+size,true);tag(8,'WAVE');tag(12,'fmt ');view.setUint32(16,16,true);
  view.setUint16(20,1,true);view.setUint16(22,1,true);view.setUint32(24,rate,true);view.setUint32(28,rate*2,true);view.setUint16(32,2,true);view.setUint16(34,16,true);
  tag(36,'data');view.setUint32(40,size,true);
  for(let offset=44;offset<44+size;offset+=2)view.setInt16(offset,sample,true);
  return Array.from(new Uint8Array(buffer));
}
async function beginStream(shell){
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.08),40);
  shell.frames(new Float32Array(512),76);await ticks();
  return shell.commands.find(([name])=>name==='talk')[1].requestId;
}
function sendPacket(shell,requestId,sequence,seconds,sample,streaming=true){
  shell.events.get('soulbot:audio-chunk')({payload:{requestId,sequence,streaming,wav:pcmPacket(seconds,sample)}});
}
test('live reply caption follows actual phrase playback and drops unplayed suffix on interruption',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(()=>{}):undefined);
  const id=await beginStream(shell),el=shell.elements;
  const phrase=(firstSequence,endSequence,text)=>shell.events.get('soulbot:reply-phrase')({payload:{requestId:id,firstSequence,endSequence,text,modelLabel:'Gemini · model'}});
  phrase(0,null,'First spoken sentence.');phrase(0,1,'First spoken sentence.');
  phrase(1,null,'Second unheard sentence.');phrase(1,2,'Second unheard sentence.');
  sendPacket(shell,id,0,.4,100,false);await ticks();
  assert.equal(el.get('transcript-list').children.length,0);
  shell.calls.playing.dispatchEvent(new Event('playing'));await ticks();
  assert.equal(el.get('transcript-list').children.length,1);
  assert.equal(el.get('transcript-list').children[0].children[1].textContent,'First spoken sentence.');
  const firstWord=el.get('transcript-list').children[0].children[1].children[0];
  assert.equal(firstWord.className,'caption-word-reveal');
  sendPacket(shell,id,1,.4,100,false);await ticks();
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  shell.calls.playing.dispatchEvent(new Event('playing'));await ticks();
  assert.match(el.get('transcript-list').children[0].children[1].textContent,/Second unheard/);
  assert.equal(el.get('transcript-list').children[0].children[1].children[0],firstWord);
  shell.frames(voicedSamples(512,.08),24);await ticks();
  assert.equal(el.get('transcript-list').children[0].children[1].textContent,'First spoken sentence.');
  assert.ok(shell.commands.some(([cmd,body])=>cmd==='talk_interrupt'&&body.requestId===id&&body.playedThrough===1));
});
test('short streaming PCM packets merge without changing samples or selected sink; ack waits for entire block',async()=>{
  let finish;
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(resolve=>{finish=resolve}):undefined);
  const id=await beginStream(shell);
  sendPacket(shell,id,0,.16,100);await ticks();assert.equal(shell.calls.playing,undefined);
  shell.advance(80);sendPacket(shell,id,1,.16,200);await ticks();assert.equal(shell.calls.playing,undefined);
  shell.advance(80);sendPacket(shell,id,2,.16,300);await ticks();
  const audio=shell.calls.playing;assert.ok(audio);assert.equal(shell.calls.output,'speaker-test');
  const wav=new DataView(await (await fetch(audio.uri)).arrayBuffer());
  assert.equal(wav.getUint32(40,true),.48*24000*2);
  assert.equal(wav.getInt16(44,true),100);
  assert.equal(wav.getInt16(44+.16*24000*2,true),200);
  assert.equal(wav.getInt16(44+.32*24000*2,true),300);
  sendPacket(shell,id,1,.16,999); // duplicate in currently playing block
  finish({transcript:'Test',reply:'Reply',wav:[],chunks:3});await ticks();
  assert.equal(shell.calls.played.length,1);
  assert.doesNotMatch(shell.elements.get('status-message').textContent,/First audio/);
  audio.dispatchEvent(new Event('playing'));assert.match(shell.elements.get('status-message').textContent,/First audio/);
  audio.dispatchEvent(new Event('ended'));await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk_output_finished').length,1);
  assert.equal(shell.calls.played.length,1);
});
test('initial wait is bounded and barge-in cancels buffered audio before playback',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(()=>{}):undefined);
  const id=await beginStream(shell);
  sendPacket(shell,id,0,.08,100);
  shell.advance(249);await ticks();assert.equal(shell.calls.playing,undefined);
  shell.advance(1);await ticks();assert.ok(shell.calls.playing);
  const interrupted=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(()=>{}):undefined);
  const id2=await beginStream(interrupted);
  sendPacket(interrupted,id2,0,.08,100);
  interrupted.frames(voicedSamples(512,.08),24);await ticks();
  interrupted.advance(1000);await ticks();
  assert.equal(interrupted.calls.playing,undefined);
  assert.ok(interrupted.commands.some(([name,body])=>name==='talk_interrupt'&&body.requestId===id2));
});
test('explicit whole-phrase WAV retains immediate playback while final stream flushes tiny remaining block',async()=>{
  let finish;
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(resolve=>{finish=resolve}):undefined);
  const id=await beginStream(shell);
  sendPacket(shell,id,0,.1,400,false);await ticks();assert.ok(shell.calls.playing);
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  sendPacket(shell,id,1,.08,500,true);await ticks();assert.equal(shell.calls.played.length,1);
  finish({transcript:'Test',reply:'Reply',wav:[],chunks:2});await ticks();
  assert.equal(shell.calls.played.length,2);
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  assert.ok(shell.commands.some(([name])=>name==='talk_output_finished'));
});


test('caption stream allows scrolling old lines without snapping down, and Latest resumes following',async()=>{
  const shell=preview(async()=>undefined),el=shell.elements,view=el.get('caption-scroll');
  view.scrollHeight=600;view.clientHeight=120;view.scrollTop=480;
  view.scrollTop=100;
  view.dispatchEvent(new Event('wheel'));
  view.dispatchEvent(new Event('scroll'));
  assert.equal(view.dataset.follow,'false');
  assert.equal(el.get('caption-follow').hidden,false);
  el.get('caption-follow').dispatchEvent(new Event('click'));
  assert.equal(view.scrollTop,600);
  assert.equal(view.dataset.follow,'true');
  assert.equal(el.get('caption-follow').hidden,true);
  assert.equal(shell.calls.mic,0);
});


test('adaptive voice detection registers a quiet real-length turn and ignores lower ambient noise',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?{transcript:'Quiet phrase',reply:'Okay',wav:[]}:undefined);
  await shell.start();await ticks();
  const low=new Float32Array(512).fill(.0010),quiet=voicedSamples(512,.0036),silence=new Float32Array(512);
  shell.frames(low,100);shell.frames(silence,80);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,0);
  shell.frames(quiet,25);
  assert.ok(Number(shell.elements.get('mic-input-level').value)>.1);
  assert.equal(shell.elements.get('talk-stage').dataset.stage,'recording');
  shell.frames(silence,80);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,1);
});
test('short meaningful speech passes the endpoint while isolated one-frame noise does not',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?{transcript:'Yes',reply:'Okay',wav:[]}:undefined);
  await shell.start();await ticks();
  const voiced=voicedSamples(512,.022),silence=new Float32Array(512);
  shell.frames(voiced,1);shell.frames(silence,80);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,0);
  shell.frames(voiced,12);shell.frames(silence,80);await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,1);
});


test('successful call start and end trigger distinct cue animation states without extra microphone acquisition',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:undefined),el=shell.elements;
  await shell.start();await ticks();
  assert.equal(el.get('talk-stage').dataset.callTransition,'start');
  el.get('talk').dispatchEvent(new Event('click'));await ticks();
  assert.equal(el.get('talk-stage').dataset.callTransition,'end');
  assert.equal(shell.calls.mic,1);
});


test('call start and end synthesize short opposing two-note cues; disabling sound leaves only animations',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:undefined,null,true),el=shell.elements;
  await shell.start();await ticks();
  assert.deepEqual(shell.calls.cueNotes.map(n=>n.frequency),[440,659.25]);
  assert.ok(shell.calls.cueNotes.every(n=>n.stopAt-n.at<.065));
  el.get('talk').dispatchEvent(new Event('click'));await ticks();
  assert.deepEqual(shell.calls.cueNotes.map(n=>n.frequency),[440,659.25,659.25,440]);
  el.get('call-sounds').checked=false;
  el.get('call-sounds').dispatchEvent(new Event('change'));
  await shell.start();await ticks();
  assert.equal(shell.calls.cueNotes.length,4);
  assert.equal(el.get('talk-stage').dataset.callTransition,'start');
});

test('local ringback plays during a slow call preparation and stops before microphone capture or cancellation',async()=>{
  let lease;
  const shell=preview(async name=>name==='capture_begin'?new Promise(resolve=>{lease=resolve;}):undefined,null,true);
  const started=shell.start();await ticks();shell.advance(150);await ticks();
  assert.equal(shell.calls.mic,0);
  assert.deepEqual(shell.calls.cueNotes.map(n=>n.frequency),[425]);
  shell.advance(2400);await ticks();
  assert.deepEqual(shell.calls.cueNotes.map(n=>n.frequency),[425,425]);
  lease(17);await started;await ticks();
  assert.equal(shell.calls.mic,1);
  assert.deepEqual(shell.calls.cueNotes.map(n=>n.frequency),[425,425,440,659.25]);
  shell.advance(5000);await ticks();assert.equal(shell.calls.cueNotes.length,4);

  const other=preview(async name=>name==='capture_begin'?new Promise(resolve=>{lease=resolve;}):undefined,null,true);
  const pending=other.start();await ticks();other.advance(150);await ticks();
  other.elements.get('talk').dispatchEvent(new Event('click'));await ticks();
  other.advance(5000);lease(17);await pending;await ticks();
  assert.equal(other.calls.mic,0);
  assert.deepEqual(other.calls.cueNotes.map(n=>n.frequency),[425]);
});
test('explicit microphone settings test uses its own lease, meters voice and closes on navigation without model or transcript calls',async()=>{
  const shell=preview(async name=>name==='mic_test_begin'?91:undefined),el=shell.elements;
  assert.equal(shell.calls.mic,0);
  el.get('mic-test-toggle').dispatchEvent(new Event('click'));await ticks();await ticks();
  assert.equal(shell.calls.mic,1);
  assert.deepEqual(shell.commands.map(([name])=>name),['mic_test_begin']);
  shell.frames(voicedSamples(512,.025),12);
  assert.match(el.get('mic-test-status').textContent,/Voice detected/);
  assert.ok(Number(el.get('mic-test-level').value)>.25);
  const event=Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:'talk'}});
  shell.window.dispatchEvent(event);await ticks();
  assert.ok(shell.calls.tracksStopped);
  assert.ok(shell.commands.some(([name,body])=>name==='mic_test_end'&&body.captureId===91));
  assert.equal(shell.commands.some(([name])=>['capture_begin','talk','caption_preview','voice_studio_capture_begin'].includes(name)),false);
});
test('manual threshold slider switches off automatic sensitivity and persists choice; noise suppression is local',()=>{
  const shell=preview(async()=>undefined),el=shell.elements;
  el.get('mic-sensitivity').value='90';
  el.get('mic-sensitivity').dispatchEvent(new Event('input'));
  assert.equal(el.get('mic-auto-sensitivity').checked,false);
  assert.equal(shell.stored.get('soulbot:mic-sensitivity'),'90');
  assert.equal(shell.stored.get('soulbot:mic-auto-sensitivity'),'disabled');
  assert.match(el.get('mic-sensitivity-db').textContent,/-56 dB/);
  el.get('noise-suppression').checked=false;
  el.get('noise-suppression').dispatchEvent(new Event('change'));
  assert.equal(shell.stored.get('soulbot:noise-suppression'),'disabled');
  assert.equal(shell.calls.mic,0);
});
test('denied microphone test lease never requests the browser microphone',async()=>{
  const shell=preview(async name=>{throw Error(name==='mic_test_begin'?'Mic in use.':'Unexpected call');}),el=shell.elements;
  el.get('mic-test-toggle').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.calls.mic,0);
  assert.match(el.get('mic-test-status').textContent,/Mic in use/);
});


test('legacy Italian preference is passed as fallback to the native capture lease',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:undefined,null,false,'it');
  assert.equal(shell.stored.get('soulbot:speech-language'),'it');
  assert.equal(shell.calls.mic,0);
  await shell.start();await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='capture_begin')[1].speechLanguage,'it');
});

test('native ASR begins tentatively during a short pause and final utterance WAV is byte-identical',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='asr_prepare'?{transcript:'Come va?'}:name==='talk'?{transcript:'test',reply:'Okay',wav:[]}:undefined);
  await shell.start();await ticks();
  shell.events.get('soulbot:speech-engine')({payload:'Qwen3-ASR Native Q8 · Italian'});
  const speech=voicedSamples(512,.04),silence=new Float32Array(512);
  shell.frames(speech,80);shell.frames(silence,21);await ticks();
  const tentative=shell.commands.find(([cmd])=>cmd==='asr_prepare');
  assert.ok(tentative);
  assert.equal(shell.commands.some(([cmd])=>cmd==='talk'),false);
  shell.frames(silence,75);await ticks();
  const final=shell.commands.find(([cmd])=>cmd==='talk');
  assert.ok(final);
  assert.deepEqual(tentative[1].wav,final[1].wav);
});

test('qualified local denoiser batches frames, resets on mute, falls back on invalid output',async()=>{
  let failed=false;
  const shell=preview(async(name,body)=>{
    if(name==='capture_begin')return {captureId:17,denoiseReady:true};
    if(name==='denoise_capture')return body.reset?[]:failed?[]:body.samples;
  });
  await shell.start();await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='capture_begin')[1].noiseFilter,true);
  assert.equal(shell.calls.micConstraints.audio.noiseSuppression,false);
  shell.frames(voicedSamples(512,.08),1);await ticks();
  const first=shell.commands.find(([cmd])=>cmd==='denoise_capture')[1];
  assert.equal(first.samples.length,480);
  shell.elements.get('mute-mic').dispatchEvent(new Event('click'));await ticks();await ticks();
  assert.ok(shell.commands.some(([cmd,body])=>cmd==='denoise_capture'&&body.reset&&body.samples.length===0));
  const baseline=shell.commands.length;
  shell.frames(voicedSamples(512,.08),4);await ticks();
  assert.equal(shell.commands.length,baseline);
  shell.elements.get('mute-mic').dispatchEvent(new Event('click'));await ticks();
  failed=true;shell.frames(voicedSamples(512,.08),1);await ticks();
  assert.match(shell.elements.get('noise-suppression-status').textContent,/WebRTC/);
  const count=shell.commands.filter(([cmd])=>cmd==='denoise_capture').length;
  shell.frames(voicedSamples(512,.08),4);await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='denoise_capture').length,count);
});
test('a longer narrative tolerates an internal sentence pause but an explicit question remains fast',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='asr_prepare'?{transcript:'Il treno arriva alla stazione e poi parte verso un altro paese.'}:undefined);
  await shell.start();await ticks();
  shell.events.get('soulbot:speech-engine')({payload:'Qwen3-ASR Native Q8 · Italian'});
  const speech=voicedSamples(512,.04),silence=new Float32Array(512);
  shell.frames(speech,300);shell.frames(silence,21);await ticks();
  shell.frames(silence,65);await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='talk').length,0);
  shell.frames(speech,70);shell.frames(silence,21);await ticks();
  shell.frames(silence,130);await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='talk').length,1);
  assert.equal(vm.runInContext("narrativePause('Mi puoi spiegare come funziona il programma?', 4)",shell.sandbox),false);
});
test('partial ASR holds a hesitant Italian thought then reuses every fragment in one turn',async()=>{
  let probes=0;
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='asr_prepare')return {transcript:++probes===1?'Stavo pensando che...':'Stavo pensando che possiamo provarlo.'};
    if(name==='talk')return {transcript:'Stavo pensando che possiamo provarlo.',reply:'Va bene.',wav:[]};
  });
  await shell.start();await ticks();
  shell.events.get('soulbot:speech-engine')({payload:'Qwen3-ASR Native Q8 · Italian'});
  const speech=voicedSamples(512,.04),silence=new Float32Array(512);
  shell.frames(speech,80);shell.frames(silence,21);await ticks();
  const first=shell.commands.find(([cmd])=>cmd==='asr_prepare')[1];
  shell.frames(silence,100);await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='talk').length,0);
  shell.frames(speech,80);shell.frames(silence,21);await ticks();
  shell.frames(silence,100);await ticks();
  const finals=shell.commands.filter(([cmd])=>cmd==='talk');
  assert.equal(finals.length,1);assert.equal(probes,2);
  assert.ok(finals[0][1].wav.length>first.wav.length*2);
  assert.deepEqual(finals[0][1].wav,shell.commands.filter(([cmd])=>cmd==='asr_prepare').at(-1)[1].wav);
});

test('PCM output uses one audio clock, contiguous scheduling, chosen sink, and only acknowledges actual completion',async()=>{
  let finish;
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(resolve=>{finish=resolve}):undefined,null,false,null,null,true);
  const id=await beginStream(shell);
  sendPacket(shell,id,0,.4,100);shell.advance(40);
  sendPacket(shell,id,1,.4,200);await ticks();
  assert.equal(shell.calls.playing,undefined);
  assert.equal(shell.calls.output,'speaker-test');
  assert.equal(shell.calls.scheduled.length,2);
  assert.ok(Math.abs(shell.calls.scheduled[1].when-(shell.calls.scheduled[0].when+.4))<1e-8);
  assert.ok(Math.abs(shell.calls.scheduled[1].buffer.getChannelData(0)[0]-200/32768)<1e-8);
  sendPacket(shell,id,2,.8,300,false);await ticks();
  assert.equal(shell.calls.scheduled.length,3);
  assert.ok(Math.abs(shell.calls.scheduled[2].when-(shell.calls.scheduled[1].when+.4))<1e-8);
  sendPacket(shell,id,1,.2,999);assert.equal(shell.calls.scheduled.length,3);
  finish({transcript:'Test',reply:'Reply',wav:[],chunks:3});await ticks();
  shell.advance(36);
  assert.match(shell.elements.get('status-message').textContent,/First audio/);
  shell.calls.scheduled[0].onended();shell.calls.scheduled[1].onended();await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk_output_finished').length,0);
  shell.calls.scheduled[2].onended();await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk_output_finished').length,1);
});
test('PCM playout interrupts all future scheduled audio and settles only after final signal even after starvation',async()=>{
  let finish;
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(resolve=>{finish=resolve}):undefined,null,false,null,null,true);
  const id=await beginStream(shell);
  sendPacket(shell,id,0,.8,100,false);await ticks();
  shell.calls.scheduled[0].onended();await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk_output_finished').length,0);
  finish({transcript:'Test',reply:'Reply',wav:[],chunks:1});await ticks();
  assert.equal(shell.commands.filter(([name])=>name==='talk_output_finished').length,1);
  const second=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(()=>{}):undefined,null,false,null,null,true);
  const id2=await beginStream(second);
  sendPacket(second,id2,0,.8,100,false);sendPacket(second,id2,1,.8,100,false);await ticks();
  second.frames(voicedSamples(512,.08),24);await ticks();
  assert.ok(second.calls.scheduled.every(node=>node.stopped));
  assert.ok(second.commands.some(([name,body])=>name==='talk_interrupt'&&body.requestId===id2));
  assert.equal(second.commands.filter(([name])=>name==='talk_output_finished').length,0);
});

test('companion loads before call, never asks mic until explicit Start after ready',async()=>{
  let finish;
  const shell=preview(async(name,body)=>{
    if(name==='companion_prepare')return new Promise(resolve=>{finish=resolve;});
    if(name==='capture_begin')return 17;
  },null,false,null,null,false,true);
  await ticks();
  assert.equal(shell.calls.mic,0);
  assert.equal(shell.elements.get('talk').disabled,true);
  assert.equal(shell.elements.get('status-label').textContent,'Loading companion');
  await shell.start();assert.equal(shell.calls.mic,0);
  finish('Companion ready. Microphone off.');await ticks();
  assert.equal(shell.elements.get('status-label').textContent,'Companion ready');
  assert.equal(shell.elements.get('talk').disabled,false);
  assert.equal(shell.calls.mic,0);
  await shell.start();assert.equal(shell.calls.mic,1);
  assert.deepEqual(shell.commands.filter(c=>['companion_prepare','capture_begin'].includes(c[0])).map(c=>c[0]),['companion_prepare','capture_begin']);
});
test('ordinary Characters navigation keeps a pending and then ready companion, no second load on Call',async()=>{
  let finish;
  const shell=preview(async(name)=>{if(name==='companion_prepare')return new Promise(resolve=>{finish=resolve;});if(name==='capture_begin')return 17;},null,false,null,null,false,true);
  await ticks();
  shell.window.dispatchEvent(new Event('soulbot:pause-talk'));
  shell.window.dispatchEvent(Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:'characters'}}));
  await ticks();
  assert.equal(shell.commands.filter(c=>c[0]==='companion_cancel').length,0);
  finish('Companion ready.');await ticks();
  shell.window.dispatchEvent(Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:'talk'}}));
  await ticks();assert.equal(shell.elements.get('status-label').textContent,'Companion ready');
  assert.equal(shell.calls.mic,0);
  assert.equal(shell.commands.filter(c=>c[0]==='companion_prepare').length,1);
  await shell.start();assert.equal(shell.calls.mic,1);
  assert.deepEqual(shell.commands.filter(c=>['companion_prepare','capture_begin'].includes(c[0])).map(c=>c[0]),['companion_prepare','capture_begin']);
});
test('meaningful active character change invalidates prior warmup even outside Talk',async()=>{
  let finish;
  let attempts=0;
  const shell=preview(async(name)=>{if(name==='companion_prepare'){attempts++;if(attempts===1)return new Promise(resolve=>{finish=resolve;});return 'Companion ready.';}},null,false,null,null,false,true);
  await ticks();const nonce=shell.commands.find(c=>c[0]==='companion_prepare')[1].nonce;
  shell.window.dispatchEvent(Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:'characters'}}));
  shell.window.dispatchEvent(new Event('soulbot:characters-updated'));await ticks();
  assert.ok(shell.commands.some(c=>c[0]==='companion_cancel'&&c[1].nonce===nonce));
  finish('Stale companion ready.');await ticks();assert.notEqual(shell.elements.get('status-message').textContent,'Stale companion ready.');
  shell.window.dispatchEvent(Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:'talk'}}));await ticks();
  assert.equal(attempts,2);assert.equal(shell.calls.mic,0);
});
test('prewarm failure exposes retry without opening the microphone',async()=>{
  let attempt=0;
  const shell=preview(async(name)=>{if(name==='companion_prepare'){attempt++;if(attempt===1)throw Error('Missing local model');return 'Companion ready.';}},null,false,null,null,false,true);
  await ticks();assert.match(shell.elements.get('status-message').textContent,/Missing local model/);
  assert.equal(shell.elements.get('talk-control-label').textContent,'Retry companion');
  assert.equal(shell.calls.mic,0);
  await shell.start();await ticks();assert.equal(shell.elements.get('status-label').textContent,'Companion ready');
  assert.equal(shell.calls.mic,0);
});

test('opening greeting only follows explicit call, uses normal playout, no fake user turn',async()=>{
  let finish;
  const shell=preview(async(name)=>{
    if(name==='companion_prepare')return 'Companion ready.';
    if(name==='capture_begin')return 17;
    if(name==='companion_greet')return new Promise(resolve=>{finish=resolve;});
  },null,false,null,null,false,true,true);
  await ticks();
  assert.equal(shell.calls.mic,0);
  assert.equal(shell.commands.filter(c=>c[0]==='companion_greet').length,0);
  await shell.start();await ticks();assert.equal(shell.calls.mic,1);
  const greet=shell.commands.find(c=>c[0]==='companion_greet');
  assert.equal(greet[1].captureId,17);assert.match(greet[1].requestId,/^greet-/);
  assert.equal(shell.commands.filter(c=>c[0]==='talk').length,0);
  shell.events.get('soulbot:audio-chunk')({payload:{requestId:greet[1].requestId,sequence:0,streaming:false,wav:pcmPacket(.12)}});
  finish({transcript:'',reply:'Ehi, ciao! Come va?',chunks:1,wav:[]});await ticks();
  assert.equal(shell.elements.get('transcript-list').children.length,0);
  assert.ok(shell.calls.playing);
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();
  assert.equal(shell.elements.get('transcript-list').children.length,1);
  assert.ok(shell.commands.some(c=>c[0]==='talk_output_finished'&&c[1].requestId===greet[1].requestId));
  assert.equal(shell.commands.filter(c=>c[0]==='companion_greet').length,1);
});
test('speaking over the opening cancels it and a late greeting does not appear',async()=>{
  let finish;
  const shell=preview(async(name)=>{
    if(name==='companion_prepare')return 'Companion ready.';
    if(name==='capture_begin')return 17;
    if(name==='companion_greet')return new Promise(resolve=>{finish=resolve;});
  },null,false,null,null,false,true,true);
  await ticks();await shell.start();await ticks();
  const greet=shell.commands.find(c=>c[0]==='companion_greet')[1].requestId;
  shell.frames(voicedSamples(2048,.08),9);await ticks();
  assert.ok(shell.commands.some(c=>c[0]==='talk_interrupt'&&c[1].requestId===greet));
  finish({reply:'Late hello',chunks:1,wav:[]});await ticks();
  assert.equal(shell.elements.get('transcript-list').children.length,0);
  assert.equal(shell.commands.filter(c=>c[0]==='companion_greet').length,1);
});
test('opening voice failure leaves the microphone usable without another greeting',async()=>{
  const shell=preview(async(name)=>{
    if(name==='companion_prepare')return 'Companion ready.';
    if(name==='capture_begin')return 17;
    if(name==='companion_greet')throw Error('Voice unavailable.');
  },null,false,null,null,false,true,true);
  await ticks();await shell.start();await ticks();
  assert.equal(shell.calls.mic,1);assert.equal(shell.elements.get('status-label').textContent,'Listening');
  assert.equal(shell.commands.filter(c=>c[0]==='companion_greet').length,1);
});

test('semantic farewell closes the same desktop call only after the goodbye has played',async()=>{
  const shell=preview(async(name)=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'Ok, ci sentiamo domani.',reply:'A domani!',wav:[82,73,70,70],endCall:true};
    return undefined;
  });
  await shell.start();await ticks();
  shell.frames(voicedSamples(2048,.08),9);shell.frames(new Float32Array(2048),18);await ticks();
  assert.ok(shell.calls.playing);assert.equal(shell.calls.tracksStopped,false);
  assert.ok(!shell.commands.some(([name])=>name==='capture_end'));
  shell.calls.playing.dispatchEvent(new Event('ended'));await ticks();await ticks();
  assert.equal(shell.calls.tracksStopped,true);
  const completed=shell.commands.findIndex(([name])=>name==='talk_output_finished');
  const ended=shell.commands.findIndex(([name])=>name==='capture_end');
  assert.ok(completed>=0&&ended>completed);
  assert.equal(shell.elements.get('status-label').textContent,'Idle');
});

test('interrupting a proposed farewell cannot close a newer turn',async()=>{
  let turn=0;
  const shell=preview(async(name)=>{
    if(name==='capture_begin')return 17;
    if(name==='talk'&&turn++===0)return {transcript:'A dopo.',reply:'A presto!',wav:[82,73,70,70],endCall:true};
    if(name==='talk')return new Promise(()=>{});
    return undefined;
  });
  await shell.start();await ticks();
  const speech=voicedSamples(2048,.08),silence=new Float32Array(2048);
  shell.frames(speech,9);shell.frames(silence,18);await ticks();
  const goodbye=shell.calls.playing;assert.ok(goodbye);
  shell.frames(speech,9);shell.frames(silence,18);await ticks();
  goodbye.dispatchEvent(new Event('ended'));await ticks();
  assert.ok(!shell.commands.some(([name])=>name==='capture_end'));
  assert.equal(shell.calls.tracksStopped,false);
});

test('semantic overlap keeps playback alive until a meaningful utterance is confirmed',async()=>{
  let recognized=false;
  const shell=preview(async (name,body)=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'First words',reply:'A reply',wav:[82,73,70,70]};
    if(name==='asr_prepare'&&body?.verifyInterruption)return recognized;
  },null,false,null,null,false,false,false,true);
  await shell.start();await ticks();
  const voice=voicedSamples(512,.08),silence=new Float32Array(512);
  shell.frames(voice,40);shell.frames(silence,100);await ticks();
  const first=shell.calls.playing;assert.ok(first);
  shell.frames(voice,25);assert.notEqual(first.paused,true);
  shell.frames(silence,140);await ticks();
  assert.ok(shell.commands.some(([name,body])=>name==='asr_prepare'&&body.verifyInterruption));
  assert.notEqual(first.paused,true);
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,1);
  recognized=true;
  shell.frames(voice,40);shell.frames(silence,140);await ticks();
  assert.equal(first.paused,true);
  assert.equal(shell.commands.filter(([name])=>name==='talk').length,2);
});

test('overlapping speech never starts redundant preview or speculative pause ASR',async()=>{
  const shell=preview(async(name,body)=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return {transcript:'First words',reply:'A reply',wav:[82,73,70,70]};
    if(name==='asr_prepare'&&body?.verifyInterruption)return false;
  },null,false,null,null,false,false,false,true);
  await shell.start();await ticks();
  const voice=voicedSamples(512,.08),silence=new Float32Array(512);
  shell.frames(voice,40);shell.frames(silence,100);await ticks();
  assert.ok(shell.calls.playing);
  const baseline=shell.commands.length;
  vm.runInContext('speechEngineNative=true',shell.sandbox);
  shell.frames(voice,350);await ticks();
  shell.frames(silence,140);await ticks();
  const during=shell.commands.slice(baseline);
  assert.equal(during.filter(([cmd])=>cmd==='caption_preview').length,0);
  assert.equal(during.filter(([cmd,body])=>cmd==='asr_prepare'&&!body.verifyInterruption).length,0);
  assert.equal(during.filter(([cmd,body])=>cmd==='asr_prepare'&&body.verifyInterruption).length,1);
});


test('captions show the response source on its own row, not on user words',()=>{
  const shell=preview(async()=>undefined);
  vm.runInContext("append('user','Ciao');append('soulbot','Buongiorno!',undefined,'Groq · openai/gpt-oss-120b');",shell.sandbox);
  const rows=shell.elements.get('transcript-list').children;
  assert.equal(rows[0].children.length,2);
  assert.equal(rows[1].children.length,2);
  assert.equal(rows[1].children[0].children[1].textContent,'GPT-OSS 120B');
  assert.equal(rows[1].children[0].children[1].title,'Groq · openai/gpt-oss-120b');
  assert.equal(vm.runInContext("compactModelLabel('Gemini · gemini-3.5-flash-lite')",shell.sandbox),'Gemini 3.5');
  assert.equal(vm.runInContext("compactModelLabel('Cloudflare · @cf/google/gemma-4-26b-a4b-it')",shell.sandbox),'Gemma 4');
  assert.equal(vm.runInContext("compactModelLabel('Local · qwen3.5-4b-q4_k_m')",shell.sandbox),'Qwen 3.5 4B');
  assert.equal(vm.runInContext("compactModelLabel('Local · qwen3.5-9b-q4_k_m')",shell.sandbox),'Qwen 3.5 9B');
  assert.equal(rows[1].dataset.model,'true');
});


test('interrupting PCM schedules a 25ms fade on only the old output lane',async()=>{
  const shell=preview(async name=>name==='capture_begin'?17:name==='talk'?new Promise(()=>{}):undefined,null,false,null,null,true);
  const id=await beginStream(shell);sendPacket(shell,id,0,.8,100,false);await ticks();
  vm.runInContext(`globalThis.fade=[];const gain=playback.gain.gain;gain.cancelScheduledValues=t=>fade.push(['cancel',t]);gain.setValueAtTime=(v,t)=>fade.push(['set',v,t]);gain.linearRampToValueAtTime=(v,t)=>fade.push(['ramp',v,t]);stopAudio(true);`,shell.sandbox);
  const values=vm.runInContext('JSON.stringify(fade)',shell.sandbox);const fade=JSON.parse(values);
  assert.equal(fade[2][0],'ramp');assert.equal(fade[2][1],0);assert.ok(Math.abs(fade[2][2]-fade[1][2]-.025)<1e-8);
  assert.ok(shell.calls.scheduled.every(node=>node.stopped));
});

test('corrected caption replaces the exact current user row without speaking metadata',async()=>{
  let finish;
  const shell=preview(async name=>{
    if(name==='capture_begin')return 17;
    if(name==='talk')return new Promise(resolve=>{finish=resolve;});
  });
  await shell.start();await ticks();
  shell.frames(voicedSamples(512,.08),40);shell.frames(new Float32Array(512),80);await ticks();
  const requestId=shell.commands.find(([cmd])=>cmd==='talk')[1].requestId;
  const status=shell.events.get('soulbot:status');
  status({payload:{requestId,stage:'thinking',message:'parlami di uor uick'}});
  const list=shell.elements.get('transcript-list');
  assert.equal(list.children.length,1);
  const row=list.children[0];row.isConnected=true;list.lastElementChild=row;
  status({payload:{requestId:'stale-request',stage:'corrected',message:'wrong'}});
  assert.match(row.textContent,/uor uick/);
  status({payload:{requestId,stage:'corrected',message:'Parlami di Warwick.'}});
  assert.equal(list.children.length,1);
  assert.match(row.textContent,/Parlami di Warwick\./);
  assert.equal(row.children[1].title,'parlami di uor uick');
  assert.equal(row.dataset.corrected,'true');
  finish({transcript:'Parlami di Warwick.',reply:'Certo!',wav:[]});await ticks();
  assert.equal(list.children.filter(item=>item.dataset.role==='user').length,1);
});
