const assert=require('node:assert/strict');
const fs=require('node:fs');
const vm=require('node:vm');
const test=require('node:test');
const renderer=fs.readFileSync(require('node:path').join(__dirname,'../web/renderer.js'),'utf8');
const helper=renderer.slice(renderer.indexOf('function speechShape('),renderer.indexOf('function paintSensitivity('));
const {trackVoice,resetVoiceHistory}=vm.runInNewContext(helper+'\n({trackVoice,resetVoiceHistory})');
const sampleRate=48000, len=512;
const state=()=>({floor:.0015,onset:0});
function run(gate,cb,count,opts={}){
 const onset=[];
 for(let frame=0;frame<count;frame++){
  const input=Float32Array.from({length:len},(_,i)=>cb(i+frame*len,frame));
  const rms=Math.sqrt(input.reduce((s,x)=>s+x*x,0)/len);
  onset.push(trackVoice(gate,input,sampleRate,rms,{threshold:.0025,...opts}));
 }
 return onset;
}
const noisy=(()=>{let s=5;return ()=>{s=(Math.imul(s,1664525)+1013904223)|0;return s/2147483648;};})();
const vowel=(hz,rate,i)=>.006*(.8+.2*Math.sin(i/300))*Math.sin(2*Math.PI*hz*i/rate)+.003*Math.sin(2*Math.PI*2*hz*i/rate);
const shortVowel=i=>vowel(157,sampleRate,i);
test('room-tone broadband noise, low mains hum and short taps cannot start a turn or cut playback',()=>{
 for(const playing of [false,true]){
  const gate=state();
  assert.ok(run(gate,()=>.021*noisy(),20,{playing}).every(x=>!x.started));
  assert.ok(run(gate,i=> i%len<8?.5*noisy():0,8,{playing}).every(x=>!x.started));
  assert.ok(run(gate,i=>.022*Math.sin(2*Math.PI*50*i/sampleRate),8,{playing}).every(x=>!x.started));
 }
});
test('adaptive floor learns above-threshold background only while listening',()=>{
 const idle=state(),playback=state();
 run(idle,()=>.020*noisy(),100);
 run(playback,()=>.020*noisy(),100,{playing:true});
 assert.ok(idle.floor>.009);
 assert.equal(playback.floor,.0015);
});
test('512-sample callback at 48 and 44.1 kHz qualifies five pitches and resets',()=>{
 for(const rate of [44100,48000])for(const hz of [90,120,157,220,300]){
  for(const playing of [false,true]){
   const gate=state();let first=-1;
   for(let frame=0;frame<16;frame++){
    const input=Float32Array.from({length:len},(_,i)=>(playing?1.5:1)*vowel(hz,rate,i+frame*len));
    const rms=Math.sqrt(input.reduce((s,x)=>s+x*x,0)/len);
    const out=trackVoice(gate,input,rate,rms,{threshold:playing?.004:.0025,playing});
    if(out.started&&first<0)first=frame;
   }
   assert.ok(first>=0&&(first+1)*len/rate>=(playing?.080:.060)&&(first+1)*len/rate<=.175,`pitch ${hz} at ${rate} Hz, playing=${playing}, onset=${first}`);
   resetVoiceHistory(gate);
   const one=Float32Array.from({length:len},(_,i)=>vowel(hz,rate,i));
   assert.equal(trackVoice(gate,one,rate,.004,{threshold:.0025}).started,false,'old samples must not reactivate capture');
  }
 }
});
test('real captureFrame leaves a reply alone on noise and cancels once on qualified speech',()=>{
 const session={context:{sampleRate},floor:.0015,preroll:[],prerollTime:0,onset:0,muted:false};
 const calls=[];
 const context=vm.createContext({
  capture:session, playback:{}, active:{phase:'speaking'}, ui:{'mic-input-level':{}},
  noiseSuppression:true, inputLevel:()=>0, voiceThreshold:()=>.004,
  preRollSeconds:.32, maxSeconds:25, monotonicNow:()=>1000,
  stopTurn:()=>calls.push('stop'),show:stage=>calls.push(stage)
 });
 const start=renderer.indexOf('function captureFrame('),end=renderer.indexOf('async function start()',start);
 const captureFrame=vm.runInContext(helper+renderer.slice(start,end)+'\ncaptureFrame',context);
 for(let i=0;i<12;i++)captureFrame(session,Float32Array.from({length:len},()=>.02*noisy()));
 assert.deepEqual(calls,[]);
 assert.equal(session.segment,undefined);
 let onset=-1;
 for(let frame=0;frame<16;frame++){
  captureFrame(session,Float32Array.from({length:len},(_,i)=>1.5*shortVowel(i+frame*len)));
  if(calls.length){onset=frame;break;}
 }
 assert.ok(onset>=0&&(onset+1)*len/sampleRate>=.080&&(onset+1)*len/sampleRate<=.175,`barge-in onset frame ${onset}`);
 assert.deepEqual(calls,['stop','recording']);
 assert.ok(session.segment.parts.length>=5,'onset sample retained');
});

test('short voiced answer is retained at the submit threshold while a click remains rejected',()=>{
 const threshold=Number(renderer.match(/minSpeechSeconds = ([\d.]+)/)[1]);
 assert.ok(threshold<=.080&&threshold>=.065);
 const gate=state();
 const frames=run(gate,shortVowel,8);
 assert.ok(frames.some(x=>x.started), '85ms voiced answer starts capture');
 assert.ok(gate.onset>=threshold, 'qualified vowel is long enough to submit');
 const click=state();
 assert.ok(run(click,i=>i%len<8?.5*noisy():0,8).every(x=>!x.started));
});
