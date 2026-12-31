'use strict';

const $ = id => document.getElementById(id);
const ui = Object.fromEntries([
  'microphone','output','device-note','talk','talk-discord-state','clear','mic-input-level','mic-signal','mic-sensitivity','mic-auto-sensitivity','mic-sensitivity-db','mic-test-meter','mic-test-level','mic-test-status','mic-test-toggle','noise-suppression','deepfilter-noise','noise-suppression-status','call-sounds','status-pill','status-label',
  'status-message','last-voice-error','latency-breakdown','speech-engine-label','voice-engine-label','transcript-empty','transcript-list','talk-stage','voice-orb','talk-control-label',
  'mute-mic','mute-control-label','talk-captions-panel','talk-advanced','talk-status-summary',
  'workspace-shell','talk-live-caption','live-caption-speaker','live-caption-text','caption-scroll','caption-follow',
  'local-profile','local-profile-avatar','local-profile-name',
].map(id => [id, $(id)]));
const api = window.soulbot;
const media = navigator.mediaDevices;
const rate = 16000, maxSeconds = 30;
const preRollSeconds = 0.32, minSpeechSeconds = 0.075, tailSeconds = 0.18;
const detectionProfile={minimum:.0025,ratio:2.35};
let automaticSensitivity=getSelection('mic-auto-sensitivity')!=='disabled';
let sensitivity=Number(getSelection('mic-sensitivity'));
if(!Number.isFinite(sensitivity)||sensitivity<0||sensitivity>100)sensitivity=65;
let noiseSuppression=getSelection('noise-suppression')!=='disabled';
let preferDeepFilter=getSelection('deep-filter')!=='disabled';
const speechLanguages=new Set(['auto','it','en','de','fr','es','pt','ru','ja','zh','ko','ar','hi','nl','pl','tr','sv','ro','cs','el','yue','id','th','vi','ms','da','fi','fil','fa','hu','mk']);
// Legacy 0.1.2 global language is passed only for old profiles without a
// saved character language. Explicit character settings always win natively.
const speechLanguage=speechLanguages.has(getSelection('speech-language'))?getSelection('speech-language'):'auto';
ui['mic-auto-sensitivity'].checked=automaticSensitivity;
ui['mic-sensitivity'].value=String(sensitivity);
ui['noise-suppression'].checked=noiseSuppression;if(ui['deepfilter-noise'])ui['deepfilter-noise'].checked=preferDeepFilter;
function manualThreshold(){return Math.pow(10,(-24-36*sensitivity/100)/20);}
function voiceThreshold(floor,inTurn,playing){
  const base=automaticSensitivity
    ?Math.max(detectionProfile.minimum*(inTurn ? .72 : 1),Math.min(.035,floor*(inTurn?1.65:detectionProfile.ratio)))
    :manualThreshold()*(inTurn ? .72 : 1);
  return base*(!inTurn&&playing?1.7:1);
}
// Low-cost time-domain check, run only above the adaptive level threshold.
// A transient or broadband sound must not cancel an in-progress reply.
function speechShape(input,sampleRate,rms){
  if(input.length<64||rms<=0)return false;
  const stride=Math.max(1,Math.round(sampleRate/8000)), rate=sampleRate/stride;
  const n=Math.floor(input.length/stride), values=new Float32Array(n);
  let mean=0, populated=0;
  for(let i=0;i<n;i++){
    let sample=0;
    for(let j=0;j<stride;j++)sample+=input[i*stride+j];
    values[i]=sample/stride;mean+=values[i];
  }
  mean/=n;
  for(let i=0;i<n;i++){
    values[i]-=mean;
    if(Math.abs(values[i])>rms*.22)populated++;
  }
  if(populated<n*.28)return false;
  // Human vowel periodicity. The floor keeps unvoiced consonants as
  // preroll/tail; they need not independently start a turn.
  let best=0;
  const lo=Math.max(2,Math.floor(rate/350)),hi=Math.min(Math.floor(rate/75),Math.floor(n/3));
  for(let lag=lo;lag<=hi;lag++){
    let xy=0,xx=0,yy=0;
    for(let i=lag;i<n;i+=2){
      const a=values[i],b=values[i-lag];xy+=a*b;xx+=a*a;yy+=b*b;
    }
    const normalized=xy/Math.sqrt(xx*yy+1e-18);
    if(normalized>best)best=normalized;
    if(best>=.62)return true;
  }
  return false;
}
function resetVoiceHistory(gate){
  gate.voiceHistory=null;
  gate.onset=0;gate.aboveRun=0;
}
function trackVoice(gate,input,sampleRate,rms,{threshold,playing=false,inTurn=false,shape=true}){
  const dt=input.length/sampleRate;
  let ready=true, shaped=rms>=threshold;
  if(!inTurn)gate.aboveRun=shaped?Math.min(.048,(gate.aboveRun||0)+dt):0;
  if(shape){
    // Production sends 512 samples at 44.1/48 kHz. A single callback
    // cannot represent low voice periodicity. Reuse a rolling 48-ms
    // window, linearized only when enough history and level exist.
    const size=Math.ceil(sampleRate*.048), minimum=Math.ceil(sampleRate*.038);
    let history=gate.voiceHistory;
    if(!history||history.size!==size||history.inTurn!==inTurn){
      history=gate.voiceHistory={size,inTurn,ring:new Float32Array(size),window:new Float32Array(size),at:0,count:0};
    }
    for(const value of input){
      history.ring[history.at]=value;
      if(++history.at===size)history.at=0;
    }
    history.count=Math.min(size,history.count+input.length);
    ready=history.count>=minimum;
    if(shaped && ready){
      const offset=(history.at+size-history.count)%size;
      let square=0;
      for(let i=0;i<history.count;i++){
        const value=history.ring[(offset+i)%size];
        history.window[i]=value; square+=value*value;
      }
      shaped=speechShape(history.window.subarray(0,history.count),sampleRate,Math.sqrt(square/history.count));
    }else shaped=false;
  }
  const voiced=shaped;
  if(!inTurn){
    // Once a full acoustic window confirms speech, credit the contiguous
    // above-threshold portion of that same verified window, not extra waiting.
    // This preserves brief 120-ms utterances without accepting isolated clicks.
    gate.onset=voiced?(gate.onset===0&&shape?Math.max(dt,gate.aboveRun||0):gate.onset+dt):Math.max(0,gate.onset-dt*2);
    // Do not calibrate away a quiet voice during history priming.
    if(!voiced&&!playing&&(ready||rms<threshold)){
      const target=Math.min(.025,rms),blend=Math.exp(-dt*(target<gate.floor?4:1.75));
      gate.floor=Math.max(.00025,gate.floor*blend+target*(1-blend));
    }
  }
  return {voiced,started:gate.onset>=(playing?.10:.065)};
}
function paintSensitivity(floor=.0015){
  const threshold=voiceThreshold(floor,false,false);
  ui['mic-sensitivity-db'].textContent=(automaticSensitivity?'Auto · ':'')+Math.round(20*Math.log10(threshold))+' dB';
  ui['mic-test-meter'].style?.setProperty('--threshold',String(inputLevel(threshold)*100)+'%');
}
function selectedAudioConstraints(denoiseReady=false){
  const audio={echoCancellation:true,noiseSuppression:noiseSuppression&&!denoiseReady,autoGainControl:true,channelCount:1};
  const mic=ui.microphone.value!=='default'?ui.microphone.value:getSelection('microphone');
  if(mic!=='default')audio.deviceId={exact:mic};
  return audio;
}
function reportNoiseSettings(stream,denoiseReady=false){
  const settings=stream.getAudioTracks()[0]?.getSettings?.()||{};
  if(denoiseReady)ui['noise-suppression-status'].textContent='DeepFilterNet3 active locally · Echo cancellation enabled when supported.';
  else if(!noiseSuppression)ui['noise-suppression-status'].textContent='Local noise suppression disabled in Soulbot.';
  else if(settings.noiseSuppression===true)ui['noise-suppression-status'].textContent='Local noise suppression active.'+(settings.echoCancellation===true?' Echo cancellation active.':'');
  else ui['noise-suppression-status'].textContent='Noise suppression requested; this device has not confirmed support.';
}
ui['mic-auto-sensitivity'].addEventListener('change',()=>{
  automaticSensitivity=ui['mic-auto-sensitivity'].checked;
  saveSelection('mic-auto-sensitivity',automaticSensitivity?'enabled':'disabled');paintSensitivity();
});
ui['mic-sensitivity'].addEventListener('input',()=>{
  sensitivity=Math.max(0,Math.min(100,Number(ui['mic-sensitivity'].value)||0));
  automaticSensitivity=false;ui['mic-auto-sensitivity'].checked=false;
  saveSelection('mic-sensitivity',String(sensitivity));saveSelection('mic-auto-sensitivity','disabled');paintSensitivity();
});
ui['noise-suppression'].addEventListener('change',()=>{
  noiseSuppression=ui['noise-suppression'].checked;
  saveSelection('noise-suppression',noiseSuppression?'enabled':'disabled');
  if(micTest||micTestPending){stopMicTest();ui['mic-test-status'].textContent='Noise setting changed. Test again to apply it.';}
  else ui['noise-suppression-status'].textContent='Applies the next time microphone capture starts.';
});
ui['deepfilter-noise']?.addEventListener('change',()=>{preferDeepFilter=ui['deepfilter-noise'].checked;saveSelection('deep-filter',preferDeepFilter?'enabled':'disabled');ui['noise-suppression-status'].textContent='Applies the next time microphone capture starts.';});
let callSoundsEnabled=getSelection('call-sounds')!=='disabled';
ui['call-sounds'].checked=callSoundsEnabled;
ui['call-sounds'].addEventListener('change',()=>{
  callSoundsEnabled=ui['call-sounds'].checked;
  saveSelection('call-sounds',callSoundsEnabled?'enabled':'disabled');
  if(!callSoundsEnabled)stopRingback();
});
let transitionTimer;
function animateCallTransition(kind) {
  const stage=ui['talk-stage'];
  if(transitionTimer)clearTimeout(transitionTimer);
  stage.dataset.callTransition=kind;
  transitionTimer=setTimeout(()=>{stage.dataset.callTransition='';transitionTimer=undefined;},360);
}
// Original, quiet two-note UI cues. No network, asset or microphone input.
// Play from an already active AudioContext when joining; a short independent
// context for leaving survives teardown of the capture graph.
function playCallCue(kind,existing) {
  animateCallTransition(kind);
  if(!callSoundsEnabled)return;
  const Context=window.AudioContext||window.webkitAudioContext;
  if(!Context)return;
  let context;const own=!existing;
  try {
    context=existing||new Context();
    if(typeof context.createOscillator!=='function'||typeof context.currentTime!=='number'){
      if(own)void context.close?.().catch(()=>undefined);return;
    }
    const selected=ui.output.value!=='default'?ui.output.value:getSelection('output');
    const play=()=>{
      if(context.state==='closed')return;
      const base=context.currentTime+.012;
      const notes=kind==='start'?[440,659.25]:[659.25,440];
      for(let i=0;i<notes.length;i++){
        const at=base+i*.085,osc=context.createOscillator(),gain=context.createGain();
        osc.type='sine';osc.frequency.setValueAtTime(notes[i],at);
        gain.gain.setValueAtTime(.0001,at);
        gain.gain.exponentialRampToValueAtTime(.055,at+.010);
        gain.gain.exponentialRampToValueAtTime(.0001,at+.052);
        osc.connect(gain);gain.connect(context.destination);
        osc.onended=()=>{try{osc.disconnect();gain.disconnect();}catch{}if(own&&i===notes.length-1)void context.close().catch(()=>undefined);};
        osc.start(at);osc.stop(at+.057);
      }
    };
    void Promise.resolve(context.resume()).then(async()=>{
      if(own&&selected!=='default'&&typeof context.setSinkId==='function'){
        try{await context.setSinkId(selected);}catch{/* Keep system output. */}
      }
      play();
    }).catch(()=>{if(own)void context.close?.().catch(()=>undefined);});
  }catch{if(own&&context)void context.close?.().catch(()=>undefined);}
}
// Ringback only during an explicit local call's preparation. The short
// grace interval avoids a ring/chime collision on already-warm calls.
let ringback=null;
function stopRingback(){
  const ring=ringback;ringback=null;
  if(!ring)return;
  clearTimeout(ring.timer);
  try{ring.osc?.stop();}catch{}
  if(ring.context.state!=='closed')void ring.context.close().catch(()=>undefined);
}
function startRingback(){
  if(!callSoundsEnabled||discordPresentation())return;
  stopRingback();
  const Context=window.AudioContext||window.webkitAudioContext;
  if(!Context)return;
  try{
    const context=new Context();
    if(typeof context.createOscillator!=='function'||typeof context.currentTime!=='number'){
      void context.close().catch(()=>undefined);return;
    }
    const ring={context,timer:null,osc:null};
    ringback=ring;
    const ringOnce=()=>{
      if(ringback!==ring)return;
      if(!starting||discordPresentation()||!callSoundsEnabled){stopRingback();return;}
      try{
        const at=context.currentTime+.012,osc=context.createOscillator(),gain=context.createGain();
        ring.osc=osc;osc.type='sine';osc.frequency.setValueAtTime(425,at);
        gain.gain.setValueAtTime(.0001,at);
        gain.gain.exponentialRampToValueAtTime(.045,at+.035);
        gain.gain.exponentialRampToValueAtTime(.045,at+.70);
        gain.gain.exponentialRampToValueAtTime(.0001,at+.82);
        osc.connect(gain);gain.connect(context.destination);
        osc.onended=()=>{try{osc.disconnect();gain.disconnect();}catch{}};
        osc.start(at);osc.stop(at+.83);
        ring.timer=setTimeout(ringOnce,2400);
      }catch{stopRingback();}
    };
    void Promise.resolve(context.resume()).then(async()=>{
      if(ringback!==ring)return;
      const selected=ui.output.value!=='default'?ui.output.value:getSelection('output');
      if(selected!=='default'&&typeof context.setSinkId==='function'){try{await context.setSinkId(selected);}catch{}}
      if(ringback===ring)ring.timer=setTimeout(ringOnce,120);
    }).catch(()=>{if(ringback===ring)stopRingback();});
  }catch{}
}
function inputLevel(rms) {
  return Math.max(0,Math.min(1,(20*Math.log10(Math.max(rms,1e-6))+60)/45));
}
// Short, confidently voiced turns finish quickly; a longer or hesitating
// speaker gets extra silence. A pause is not itself an interruption.
let micTest=null,micTestPending=false,micTestGeneration=0;
function resetMicTestDisplay(){
  ui['mic-test-level'].value=0;
  ui['mic-test-toggle'].textContent='Test microphone';
  ui['mic-test-status'].textContent='Microphone off. Test your microphone to compare your voice with the threshold.';
  paintSensitivity();
}
function stopMicTest(){
  if(!micTest&&!micTestPending)return;
  micTestGeneration++;micTestPending=false;
  const prior=micTest;micTest=null;
  if(prior?.stream)dispose(prior);
  else if(prior?.context)void prior.context.close().catch(()=>undefined);
  void api?.disarmMicTest?.().catch(()=>undefined);
  resetMicTestDisplay();
}
async function startMicTest(){
  if(micTest||micTestPending||capture||starting||!api?.armMicTest||!media?.getUserMedia)return;
  const Context=window.AudioContext||window.webkitAudioContext;
  if(!Context)return;
  const revision=++micTestGeneration;
  micTestPending=true;
  ui['mic-test-toggle'].textContent='Stop test';
  ui['mic-test-status'].textContent='Requesting microphone access…';
  let context,stream;
  try{
    context=new Context();const resumed=context.resume();void resumed.catch(()=>undefined);
    micTest={context,floor:.0015,onset:0};
    await api.armMicTest();
    if(revision!==micTestGeneration)return;
    stream=await media.getUserMedia({audio:selectedAudioConstraints(),video:false});
    if(revision!==micTestGeneration){dispose({context,stream});return;}
    await resumed;
    if(revision!==micTestGeneration){dispose({context,stream});return;}
    const source=context.createMediaStreamSource(stream),processor=context.createScriptProcessor(512,1,1),mute=context.createGain();
    mute.gain.value=0;
    const test={context,stream,source,processor,mute,floor:.0015,onset:0};micTest=test;micTestPending=false;
    reportNoiseSettings(stream);
    processor.onaudioprocess=event=>{
      if(micTest!==test)return;
      const data=event.inputBuffer.getChannelData(0);let sum=0;for(const value of data)sum+=value*value;
      const rms=Math.sqrt(sum/data.length);
      const threshold=voiceThreshold(test.floor,false,false);
      const {started}=trackVoice(test,data,context.sampleRate,rms,{threshold,shape:noiseSuppression});
      ui['mic-test-level'].value=inputLevel(rms);paintSensitivity(test.floor);
      ui['mic-test-status'].textContent=started?'Voice detected — above threshold.':'Listening to microphone — below threshold.';
    };
    source.connect(processor);processor.connect(mute);mute.connect(context.destination);
    for(const track of stream.getAudioTracks())track.addEventListener('ended',()=>{if(micTest===test)stopMicTest();},{once:true});
    void refreshDevices().catch(()=>undefined);
  }catch(error){
    if(revision!==micTestGeneration)return;
    if(stream&&!micTest?.stream)dispose({context,stream});
    stopMicTest();ui['mic-test-status'].textContent=errorMessage(error);
  }
}
ui['mic-test-toggle'].addEventListener('click',()=>{if(micTest||micTestPending)stopMicTest();else void startMicTest();});
resetMicTestDisplay();
// Text from the existing speculative ASR is a hint, never a new model call.
function unfinishedThought(text){
  if(typeof text!=='string')return false;
  const clean=text.normalize('NFKC').toLowerCase().trim();
  if(!clean||clean.endsWith('?')||clean.endsWith('!'))return false;
  if(/(?:\.{3}|…)$/.test(clean))return true;
  const words=clean.replace(/[.,;:!?…]+$/u,'').trim().split(/\s+/u);
  if(words.length<2)return false;
  const tail=words.slice(-3).join(' ');
  return /(?:^|\s)(?:e|o|ma|perché|che|quindi|cioè|tipo|dunque|comunque|di|del|della|per|con|come|se|quando|and|or|but|because|that|so|with|for|to|if|when|like|um|uh|ehm|emh|mmm|come dire|let me think|un attimo|aspetta un attimo)$/u.test(tail);
}
function narrativePause(text, voiced){
  if(typeof text!=='string'||voiced<2.8)return false;
  const clean=text.normalize('NFKC').toLowerCase().trim();
  if(!clean||/[?!]$/.test(clean))return false;
  // Direct requests/completed questions keep the quick response path.
  if(/^(?:dimmi|spiegami|fammi|cerca|mostrami|scrivi|puoi|potresti|perché|come|quanto|quale|what|why|how|can you|could you|tell me|please|show me)\b/u.test(clean))return false;
  return clean.split(/\s+/u).length>=8;
}
function endSilenceSeconds(segment) {
  if(segment.overlap)return Math.min(1.20,.60+Math.min(.35,segment.voiced*.06)+Math.min(.24,segment.pauseBudget));
  if(segment.endpointUnfinished)return Math.min(2.4,1.8+Math.min(.6,segment.pauseBudget));
  if(segment.endpointNarrative)return Math.min(1.40,1.02+Math.min(.38,segment.pauseBudget));
  if(segment.voiced<.30)return Math.min(.50,.26+segment.voiced*.10+Math.min(.13,segment.pauseBudget));
  const extra=typeof api!=='undefined'&&typeof api?.probeInterruption==='function' ? .12 : 0;
  return Math.min(.92,.39+extra+Math.min(.24,segment.voiced*.055)+Math.min(.20,segment.pauseBudget));
}
function monotonicNow() { return performance.now(); }
function feedbackLatency(turn, session) {
  if(turn.opening){ui['status-message'].textContent='Speaking the opening greeting.';return;}
  const elapsed = Math.max(0, monotonicNow() - turn.speechEndedAt);
  session.lastLatencyMs = Math.round(elapsed);
  const parts=[];
  const span=(name,start,end)=>{if(Number.isFinite(start)&&Number.isFinite(end)&&end>=start)parts.push(name+' '+Math.round(end-start)+' ms');};
  const started=turn.requestAt??turn.submittedAt;
  span('Pause + handoff',turn.speechEndedAt,started);
  span('ASR',started,turn.asrDoneAt);
  span('Reply prefix',turn.asrDoneAt,turn.synthesisAt);
  span('Voice first block',turn.synthesisAt,turn.firstAudioAt);
  span('Playback buffer',turn.firstAudioAt,monotonicNow());
  ui['latency-breakdown'].textContent=parts.length?parts.join(' · ')+' · Total '+Math.round(elapsed)+' ms':'Total '+Math.round(elapsed)+' ms';
  ui['status-message'].textContent = `Speaking · First audio ${(elapsed / 1000).toFixed(2)} s after speech.`;
}
const stages = {
  idle: 'Idle', preparing:'Loading companion', ready:'Companion ready', 'prepare-error':'Companion unavailable', warming: 'Starting', listening: 'Listening', recording: 'Recording', muted:'Muted',
  transcribing: 'Transcribing', thinking: 'Thinking', synthesizing: 'Synthesizing',
  speaking: 'Speaking', error: 'Error',
};

let capture, active, playback, generation = 0, starting = false, outputRevision = 0;
let speechEngineNative=false;
const supportsCompanion=typeof api?.companionPrepare==='function'&&typeof api?.companionCancel==='function';
let companionPhase=supportsCompanion?'cold':'ready',companionNonce=null,workspaceTalk=true,prewarmTimer=null;
let prewarmSequence=0,discordStatus=null,discordHandoff=false;
const discordCaptionPreviews=new Map(),discordCaptionSeen=new Set();
function discordPresentation(){
  const s=discordStatus;
  if(!s||!['starting','gatewayTaskRunning','stopping'].includes(s.phase))return null;
  if(s.phase==='stopping')return 'Disconnecting from Discord…';
  if(s.switchingCompanion||discordHandoff)return 'Switching Companion…';
  if(s.companionUnavailable)return 'Companion unavailable. Check its packages or switch to another Companion.';
  if(s.phase==='starting')return 'Connecting to Discord…';
  if(s.hostingSelected&&s.voiceJoined)return 'Online on Discord';
  if(s.hostingSelected)return 'Hosting on Discord · use /join to enter voice.';
  return 'Discord hosting is active. Stop hosting to start a local call.';
}
window.addEventListener('soulbot:discord-status',event=>{
  const before=discordStatus;
  discordStatus=event.detail;discordHandoff=false;
  if(before?.personaRevision!==discordStatus?.personaRevision||before?.voiceJoined!==discordStatus?.voiceJoined){discordCaptionPreviews.clear();discordCaptionSeen.clear();clearTranscript();}
  const status=discordPresentation();
  if(status){stopRingback();cancelCompanion();show('discord',status);}
  else if(before&&before.phase!=='off'){show('idle','Microphone off.');if(workspaceTalk)void prepareCompanion();}
});
api?.onDiscordCaption?.(caption=>{
  const s=discordStatus;
  if(discordHandoff||!s?.hostingSelected||!s.voiceJoined||s.switchingCompanion||s.companionUnavailable||
      s.phase!=='gatewayTaskRunning'||!s.personaRevision||caption?.personaRevision!==s.personaRevision)return;
  const name=typeof caption.speakerName==='string'&&caption.speakerName.trim()?caption.speakerName.trim().slice(0,64):'Speaker '+String(caption.speaker);
  if(caption.role==='assistant'){
    const id=caption.captionId,state=caption.captionState;
    if(typeof id==='string'&&/^\d{1,20}$/.test(id)){
      if(state==='preview'&&!discordCaptionSeen.has(id)){
        discordCaptionSeen.add(id);if(discordCaptionSeen.size>500)discordCaptionSeen.delete(discordCaptionSeen.values().next().value);
        const entry=append('soulbot',caption.text,undefined,caption.modelLabel);
        if(entry){entry.row.dataset.preview='true';discordCaptionPreviews.set(id,entry);}
      }else if(state==='complete'||state==='retract'){
        const entry=discordCaptionPreviews.get(id);discordCaptionPreviews.delete(id);
        if(entry){if(state==='retract')removeLiveEntry(entry);else entry.row.dataset.preview='false';}
      }
    }else if(!state)append('soulbot',caption.text,undefined,caption.modelLabel);
  }else append('discord',caption.text,'Discord · '+name);
});
function cancelCompanion(){
  if(prewarmTimer!==null){clearTimeout(prewarmTimer);prewarmTimer=null;}
  const nonce=companionNonce;companionNonce=null;companionPhase=supportsCompanion?'cold':'ready';
  if(nonce)void api.companionCancel({nonce}).catch(()=>undefined);
}
async function prepareCompanion(){
  if(discordPresentation()||!supportsCompanion||!workspaceTalk||starting||capture||active||playback||companionPhase==='loading'||companionPhase==='ready')return;
  cancelCompanion();
  const nonce='prewarm-'+(typeof crypto?.randomUUID==='function'?crypto.randomUUID():Date.now().toString(36)+'-'+(++prewarmSequence));
  companionNonce=nonce;companionPhase='loading';
  show('preparing','Loading companion… Microphone off.');
  try{
    const message=await api.companionPrepare({nonce,speechLanguage:speechLanguage==='auto'?null:speechLanguage});
    if(companionNonce!==nonce||starting||capture)return;
    companionPhase='ready';
    show('ready',typeof message==='string'?message:'Companion ready. Microphone off.');
  }catch(error){
    if(companionNonce!==nonce)return;
    companionPhase='error';show('prepare-error',errorMessage(error));
  }
}
function refreshCompanion(){
  cancelCompanion();
  if(workspaceTalk&&!starting&&!capture&&!active&&!playback)void prepareCompanion();
}


const stageSummary={
  idle:'Microphone off.',preparing:'Loading companion...',ready:'Companion ready.',warming:'Starting call…',listening:'Listening to you.',recording:'Go ahead, I’m listening.',
  transcribing:'Understanding your words…',thinking:'Thinking about it…',synthesizing:'Generating speech...',
  speaking:'Speaking',muted:'Microphone muted.',
};
const captionsVisible=true;
let voiceLevel=0;
let captionFollow=true,captionAutoUntil=0;
function setVoiceLevel(level) {
  const bounded=Math.max(0,Math.min(1,Number.isFinite(level)?level:0));
  voiceLevel=bounded===0?0:voiceLevel*.35+bounded*.65;
  ui['voice-orb']?.style?.setProperty('--voice-level',voiceLevel.toFixed(3));
  if(ui['voice-orb']) ui['voice-orb'].dataset.level=voiceLevel.toFixed(3);
}
function show(stage, message) {
  const discord=discordPresentation();
  if(discord){stage='discord';message=discord;}
  if(capture?.muted && ['listening','recording'].includes(stage)){stage='muted';message='Microphone muted. Unmute to speak.';}
  ui['status-pill'].dataset.stage = stage;
  ui['status-label'].textContent = stages[stage] || stage;
  ui['status-message'].textContent = message;
  ui['talk-stage'].dataset.stage=stage;
  ui['talk-stage'].dataset.muted=String(!!capture?.muted);
  ui['talk-status-summary'].textContent=['error','prepare-error'].includes(stage)?message:stageSummary[stage]||message;
  if(['idle','error','prepare-error','preparing','ready','muted','warming','thinking','transcribing','synthesizing'].includes(stage)) setVoiceLevel(0);
  if(['error','prepare-error'].includes(stage)){
    // Retain the already visible diagnostic in memory only, even after audio
    // capture advances the status back to Listening. Never persist it.
    const last=ui['last-voice-error'];
    if(last){last.textContent='Last voice error: '+String(message||'Unknown voice error.').slice(0,420);last.hidden=false;}
    ui['talk-advanced'].open=true;
  }
  const callActive=!!(starting||capture||active||playback);
  ui.talk.hidden=!!discord;
  ui['mute-mic'].hidden=!!discord;
  if(ui['talk-discord-state']){ui['talk-discord-state'].hidden=!discord;ui['talk-discord-state'].textContent=discord||'';}
  ui.talk.disabled=!!discord||!callActive&&(!api?.talk||!media?.getUserMedia||companionPhase==='loading');
  ui.talk.dataset.callActive=String(callActive);
  const control=callActive?'End call':companionPhase==='loading'?'Loading…':companionPhase==='error'?'Retry companion':companionPhase==='cold'?'Prepare companion':'Start call';
  ui.talk.setAttribute('aria-label',control);
  ui.talk.title=control;
  ui['talk-control-label'].textContent=control;
  ui['mic-signal'].hidden=!capture;
  if(!capture||capture.muted)ui['mic-input-level'].value=0;
  ui['mute-mic'].disabled=!capture;
  ui['mute-mic'].setAttribute('aria-pressed',String(!!capture?.muted));
  ui['mute-mic'].setAttribute('aria-label',capture?.muted?'Unmute microphone':'Mute microphone');
  ui['mute-mic'].title=!capture?'Microphone off':capture.muted?'Microphone muted — click to unmute':'Microphone active — click to mute';
  ui['mute-control-label'].textContent=capture?.muted?'Unmute':'Mute';
}
function toggleMute() {
  const session=capture;
  if(!session)return;
  session.muted=!session.muted;
  if(session.muted){ui['mic-input-level'].value=0;void cancelPreview(session);resetCaptureFilter(session);}
  for(const track of session.stream.getAudioTracks())track.enabled=!session.muted;
  if(capture){capture.overlapProbe=null;capture.unfinishedOverlap=null;}
  // Do not keep recording frames that preceded a mute; do not interrupt
  // a reply that is already processing or playing.
  session.segment=undefined;session.preroll=[];session.prerollTime=0;resetVoiceHistory(session);
  if(!active&&!playback)show(session.muted?'muted':'listening',session.muted?'Microphone muted.':'Microphone active. Speak when ready.');
  else {
    ui['talk-stage'].dataset.muted=String(session.muted);
    ui['mute-mic'].setAttribute('aria-pressed',String(session.muted));
    ui['mute-mic'].setAttribute('aria-label',session.muted?'Unmute microphone':'Mute microphone');
    ui['mute-mic'].title=session.muted?'Microphone muted — click to unmute':'Microphone active — click to mute';
    ui['mute-control-label'].textContent=session.muted?'Unmute':'Mute';
    if(!playback)setVoiceLevel(0);
  }
}
function updateCaptionScroll(){
  const surface=ui['caption-scroll'];
  const top=surface.scrollTop||0;
  const remaining=Math.max(0,(surface.scrollHeight||0)-(surface.clientHeight||0)-top);
  if(monotonicNow()>=captionAutoUntil)captionFollow=remaining<=30;
  surface.dataset.atTop=String(top<=6);
  surface.dataset.follow=String(captionFollow);
  ui['caption-follow'].hidden=captionFollow;
}
function scrollCaptionLatest(smooth=false){
  if(!captionsVisible||!captionFollow)return;
  const surface=ui['caption-scroll'];
  captionAutoUntil=monotonicNow()+(smooth?400:0);
  const target=surface.scrollHeight||0;
  const reduced=window.matchMedia?.('(prefers-reduced-motion: reduce)').matches===true;
  if(surface.scrollTo)surface.scrollTo({top:target,behavior:smooth&&!reduced?'smooth':'instant'});
  else surface.scrollTop=target;
  surface.dataset.follow='true';
  ui['caption-follow'].hidden=true;
}
function syncCaptions(){
  ui['talk-captions-panel'].hidden=false;
  ui['talk-live-caption'].hidden=false;
  ui['talk-stage'].dataset.captions='true';
  captionFollow=true;scrollCaptionLatest();
}

function getSelection(key) {
  try { return localStorage.getItem('soulbot:' + key) || 'default'; } catch { return 'default'; }
}

function saveSelection(key, value) {
  try { localStorage.setItem('soulbot:' + key, value); } catch { /* selection still works this session */ }
}

// The rail follows the viewport; obsolete manual preferences never hide labels.
function syncSidebar(){
  const collapsed=window.matchMedia?.('(max-width: 760px)').matches||false;
  ui['workspace-shell'].dataset.navMode=collapsed?'collapsed':'expanded';
  return collapsed;
}
window.addEventListener('resize',syncSidebar);
syncSidebar();

// Host-local Windows account display only. Do not copy identity into memory,
 // persist its image, or use it for Discord names.
function renderOwner(identity){
  const supplied=typeof identity?.displayName==='string'?identity.displayName.trim():'';
  const text=supplied.length>0&&supplied.length<=120&&!/[\u0000-\u001f\u007f]/u.test(supplied)?supplied:'Local user';
  ui['local-profile-name'].textContent=text;
  const initials=text.split(/\s+/).filter(Boolean).slice(0,2).map(word=>Array.from(word)[0]).join('').toUpperCase();
  const target=ui['local-profile-avatar'];
  target.textContent=initials||'LU';
  const avatar=identity?.avatarDataUrl;
  if(typeof avatar==='string'&&avatar.length<=350000&&/^data:image\/png;base64,[A-Za-z0-9+/]+={0,2}$/.test(avatar)){
    const image=document.createElement('img');image.alt='';image.src=avatar;
    image.addEventListener('error',()=>{target.replaceChildren();target.textContent=initials||'LU';},{once:true});
    target.replaceChildren(image);
  }
  ui['local-profile'].setAttribute('aria-label','Windows account: '+text);
  ui['local-profile'].title=text;
}
window.addEventListener('soulbot:workspace-page',event=>{
  if(event.detail?.screen!=='settings')stopMicTest();
  workspaceTalk=event.detail?.screen==='talk';
  if(workspaceTalk){if(!capture&&!starting)void prepareCompanion();}
  // Ordinary section browsing leaves the one bounded ready/pending runtime
  // intact. A real character/model change and host/recording conflict invalidate.
});
window.addEventListener('soulbot:characters-updated',event=>{
  if(discordPresentation()){if(event.activeChanged){discordHandoff=true;clearTranscript();show('discord','Switching Companion…');}return;}
  if(!capture&&!starting)refreshCompanion();
});
renderOwner(null);
if(typeof api?.localIdentity==='function')void Promise.resolve(api.localIdentity()).then(renderOwner).catch(()=>undefined);

function setDeviceChoices(target, devices, kind, fallbackName) {
  const available = devices.filter(d => d.kind === kind && d.deviceId && d.deviceId !== 'default');
  const current = target.value !== 'default' ? target.value : getSelection(target.id);
  const items = [new Option('System default', 'default')];
  for (const [index, device] of available.entries()) {
    items.push(new Option(device.label || fallbackName + ' ' + (index + 1), device.deviceId));
  }
  target.replaceChildren(...items);
  target.value = items.some(item => item.value === current) ? current : 'default';
}

async function refreshDevices() {
  if (!media?.enumerateDevices) return;
  const devices = await media.enumerateDevices();
  setDeviceChoices(ui.microphone, devices, 'audioinput', 'Microphone');
  setDeviceChoices(ui.output, devices, 'audiooutput', 'Output');
  if (typeof HTMLMediaElement.prototype.setSinkId !== 'function') {
    ui.output.disabled = true;
    ui['device-note'].textContent = 'Output selection is unavailable here; playback uses the system default.';
  }
}

// New words are DOM nodes, not a repeatedly replaced HTML string: previously
// shown text never reanimates, and cutting an unspoken tail is immediate.
function setCaptionText(entry,value,animate=false){
  const next=String(value||'').slice(0,8000),previous=entry.renderedText??'';
  if(next===previous)return;
  if(!animate||!next.startsWith(previous)){
    entry.text.textContent=next;entry.renderedText=next;return;
  }
  const suffix=next.slice(previous.length),tokens=suffix.match(/\s+|[^\s]+/gu)||[];
  let word=0;
  // Bound animation work; a long restored message must not allocate
  // thousands of animation layers. The remainder is a single soft reveal.
  for(let i=0;i<tokens.length;){
    const token=tokens[i],node=document.createElement('span');
    if(/^\s+$/u.test(token)){node.textContent=token;i++;}
    else{
      node.className='caption-word-reveal';
      node.textContent=word>=48?tokens.slice(i).join(''):token;
      node.style.setProperty('--caption-word-delay',Math.min(260,word*28)+'ms');
      i=word>=48?tokens.length:i+1;word++;
    }
    entry.text.append(node);
  }
  entry.renderedText=next;
}
function compactModelLabel(label){
  const id=String(label||'').trim().split(/\s*·\s*/u).at(-1).split('/').at(-1).replace(/:free$/i,'');
  const families=[[/^gemini[-_ ]?([0-9]+(?:\.[0-9]+)?)/i,'Gemini'],[/^gemma[-_ ]?([0-9]+(?:\.[0-9]+)?)/i,'Gemma'],[/^qwen[-_ ]?([0-9]+(?:\.[0-9]+)?)/i,'Qwen'],[/^llama[-_ ]?([0-9]+(?:\.[0-9]+)?)/i,'Llama'],[/^gpt-oss[-_ ]?([0-9]+b)/i,'GPT-OSS'],[/^gpt[-_ ]?([0-9]+(?:\.[0-9]+)?o?)/i,'GPT'],[/^deepseek[-_ ]?(r[0-9]+|v[0-9]+(?:\.[0-9]+)?)/i,'DeepSeek'],[/^mistral[-_ ]?([0-9]+(?:\.[0-9]+)?)/i,'Mistral']];
  for(const [pattern,name] of families){
    const found=id.match(pattern);if(!found)continue;
    let short=name+' '+found[1].toUpperCase();
    // Distinguish the sized local/open model variants, without surfacing
    // quantization, instruct suffixes, provider slugs, or endpoint names.
    const sizedFamily=['Qwen','Llama','Mistral'].includes(name)||name==='Gemma'&&/^local\s*·/i.test(String(label));
    if(sizedFamily){
      const size=id.slice(found[0].length).match(/(?:^|[-_ :])([0-9]+(?:\.[0-9]+)?b)(?:$|[-_ .:])/i);
      if(size)short+=' '+size[1].toUpperCase();
    }
    return short;
  }
  if(/^claude/i.test(id)){const version=id.match(/(?:^|[-_ ])([0-9]+(?:[.-][0-9]+)?)(?:[-_ ]|$)/);return version?'Claude '+version[1].replace('-','.'):'Claude';}
  const known=id.match(/^(qwen|gemma|gemini|llama|mistral|deepseek|phi|gpt|command|cohere)/i);
  if(known)return known[0][0].toUpperCase()+known[0].slice(1).toLowerCase();
  const cleaned=id.replace(/[-_]+/g,' ').trim();
  return cleaned.length>26?cleaned.slice(0,25)+'…':cleaned||'Model';
}
function setReplyModelBadge(entry,modelLabel){
  if(typeof modelLabel!=='string'||!modelLabel.trim())return;
  const full=modelLabel.trim().slice(0,200);
  let badge=entry.badge;
  if(!badge){badge=entry.badge=document.createElement('span');badge.className='caption-model';entry.heading.append(badge);}
  badge.textContent=compactModelLabel(full);badge.title=full;badge.setAttribute('aria-label',full);
  entry.row.dataset.model='true';
}
function append(role, value, speakerName, modelLabel) {
  if (typeof value !== 'string' || !value.trim()) return;
  const row = document.createElement('li');
  row.dataset.role = role;
  const speaker = document.createElement('span');
  speaker.className = 'role';
  speaker.textContent = speakerName || (role === 'user' ? 'You' : document.getElementById('talk-character')?.textContent?.trim() || 'Soulbot');
  ui['live-caption-speaker'].dataset.partial='false';
  ui['live-caption-speaker'].textContent=speaker.textContent;
  ui['live-caption-text'].textContent=value.trim().slice(0,8000);
  const text = document.createElement('span');
  text.className='caption-message';
  const heading=document.createElement('span');heading.className='caption-heading';heading.append(speaker);
  const entry={row,heading,speaker,text,renderedText:''};
  setCaptionText(entry,value.trim(),role==='soulbot');
  if(role==='soulbot')setReplyModelBadge(entry,modelLabel);
  row.append(heading,text);
  ui['transcript-list'].append(row);
  while (ui['transcript-list'].childElementCount > 500) ui['transcript-list'].firstElementChild.remove();
  ui['transcript-empty'].hidden = true;
  ui.clear.disabled = false;
  if(captionFollow)scrollCaptionLatest(true);
  return entry;
}
function removeLiveEntry(entry){
  if(!entry)return;
  entry.row.remove?.();entry.text.textContent='';
  const list=ui['transcript-list'],latest=list.lastElementChild;
  ui['transcript-empty'].hidden=!!list.childElementCount;ui.clear.disabled=!list.childElementCount;
  ui['live-caption-speaker'].textContent=latest?.children?.[0]?.children?.[0]?.textContent||'Live captions';
  ui['live-caption-text'].textContent=latest?.children?.[1]?.textContent||'Completed phrases will appear here.';
}
function liveReply(turn,{finalText,modelLabel,interrupted=false}={}){
  if(!turn)return;
  if(typeof modelLabel==='string'&&modelLabel.trim())turn.modelLabel=modelLabel;
  const pieces=[...(turn.phrases||new Map()).values()].sort((a,b)=>a.firstSequence-b.firstSequence);
  const text=typeof finalText==='string'?finalText.trim():pieces.filter(p=>interrupted?(p.endSequence!=null&&p.endSequence<=(turn.playedThrough||0)):p.firstSequence<=(turn.startedThrough??-1)).map(p=>p.text).join(' ');
  let entry=turn.captionEntry;
  if(!text){
    if(interrupted&&entry){removeLiveEntry(entry);turn.captionEntry=null;}
    return;
  }
  if(!entry)entry=turn.captionEntry=append('soulbot',text,undefined,turn.modelLabel);
  if(!entry)return;
  setCaptionText(entry,text,!interrupted);
  entry.row.dataset.interrupted=String(interrupted);
  setReplyModelBadge(entry,turn.modelLabel);
  ui['live-caption-text'].textContent=entry.text.textContent;
  if(captionFollow)scrollCaptionLatest();
}
function beganPhrase(turn,sequence){
  turn.startedThrough=Math.max(turn.startedThrough??-1,sequence);liveReply(turn);
}
function completedPacket(turn,sequence){
  const done=turn.playedPackets||(turn.playedPackets=new Set());
  if(sequence<(turn.playedThrough||0))return;
  done.add(sequence);
  while(done.delete(turn.playedThrough||0))turn.playedThrough=(turn.playedThrough||0)+1;
}
function stopAudio(fade=false) {
  outputRevision += 1;
  if (!playback) return;
  const prior=playback;
  const { audio, uri, meter } = prior;
  playback = undefined;
  meter?.();
  setVoiceLevel(0);
  if(prior.pcm){
    const nodes=[...prior.sources];prior.sources.clear();
    if(prior.startTimer!=null)clearTimeout(prior.startTimer);
    for(const timer of prior.captionTimers||[])clearTimeout(timer);
    const context=prior.turn?.session?.context,gain=prior.gain?.gain;
    const release=()=>{for(const node of nodes)try{node.disconnect();}catch{};try{prior.analyser?.disconnect();prior.gain?.disconnect();}catch{}};
    const soft=fade&&context&&typeof gain?.linearRampToValueAtTime==='function';
    if(soft){
      try{const now=context.currentTime;gain.cancelScheduledValues(now);gain.setValueAtTime(gain.value,now);gain.linearRampToValueAtTime(0,now+.025);
        for(const node of nodes){node.onended=null;try{node.stop(now+.025);}catch{}}
        setTimeout(release,35);return;
      }catch{/* Immediate stop if the audio graph cannot schedule a fade. */}
    }
    for(const node of nodes){node.onended=null;try{node.stop();}catch{}}
    release();return;
  }
  const release=()=>{audio.pause();audio.removeAttribute('src');audio.load();URL.revokeObjectURL(uri);};
  if(fade&&typeof audio.volume==='number'&&!audio.paused&&typeof setTimeout==='function'){
    const initial=audio.volume;for(let i=1;i<=5;i++)setTimeout(()=>{if(i===5)release();else audio.volume=initial*(1-i/5);},i*5);
  }else release();
}

function settleNativeTurn(session, method, requestId, parameters={}) {
  if (!session || !requestId) return;
  const previous = session.turnSettlement;
  const invoke = () => api?.[method]?.({requestId,...parameters});
  const result = previous ? previous.then(invoke) : Promise.resolve().then(invoke);
  session.turnSettlement = result;
  // Suppress an unhandled rejection while the user is still speaking. submit
  // awaits this same promise and fails closed before it sends a new utterance.
  void result.catch(()=>undefined);
}

function stopTurn(endSession = false, session = capture) {
  void cancelPreview(session);
  const turn=active||playback?.turn;
  const requestId = turn?.id ?? playback?.requestId ?? (endSession ? session?.lastRequestId : undefined);
  if(turn?.phrases?.size)liveReply(turn,{interrupted:true});
  const playedThrough=turn?.playedThrough||0;
  const completed=!turn&&!!requestId&&session?.lastFullyPlayedRequest===requestId;
  clearPlayoutTimer(active);
  active = undefined;
  if (!endSession)settleNativeTurn(session,'stop',requestId,{interrupt:true,playedThrough});
  stopAudio(!endSession);
  return {requestId,playedThrough,completed};
}

function dispose(session) {
  if (!session) return;
  for (const track of session.stream.getTracks()) track.stop();
  if (session.processor) session.processor.onaudioprocess = null;
  try { session.processor?.disconnect(); } catch { /* already stopped */ }
  try { session.source?.disconnect(); } catch { /* already stopped */ }
  try { session.mute?.disconnect(); } catch { /* already stopped */ }
  if (session.context.state !== 'closed') void session.context.close().catch(() => undefined);
}

function stopAll(rewarm=false) {
  stopRingback();
  cancelCompanion();
  generation += 1;
  starting = false;
  const prior = capture;
  const hadCall=!!(prior||active||playback);
  capture = undefined;
  const interrupted=stopTurn(true, prior);
  dispose(prior);
  const disarmed=api?.disarmCapture?.(interrupted).catch(() => undefined);
  clearTranscript();
  show('idle', 'Microphone off.');
  if(hadCall)playCallCue('end');
  // Give the bounded local memory summarizer its existing 8-second budget.
  // A user may explicitly prepare sooner; then the native worker is cancelled.
  if(rewarm&&supportsCompanion&&workspaceTalk){
    void Promise.resolve(disarmed).then(()=>{
      if(workspaceTalk&&!capture&&!starting&&companionPhase==='cold'){
        prewarmTimer=setTimeout(()=>{prewarmTimer=null;void prepareCompanion();},8250);
      }
    });
  }
}

function wavFromChunks(chunks, fromRate) {
  const size = chunks.reduce((sum, chunk) => sum + chunk.length, 0);
  const mono = new Float32Array(size);
  let index = 0;
  for (const chunk of chunks) { mono.set(chunk, index); index += chunk.length; }
  const ratio = fromRate / rate;
  const targetSize = Math.min(rate * maxSeconds, Math.floor(size / ratio));
  const result = new ArrayBuffer(44 + targetSize * 2), view = new DataView(result);
  const tag = (offset, value) => [...value].forEach((letter, i) => view.setUint8(offset + i, letter.charCodeAt(0)));
  tag(0,'RIFF'); view.setUint32(4, 36 + targetSize * 2, true); tag(8,'WAVE');
  tag(12,'fmt '); view.setUint32(16, 16, true); view.setUint16(20, 1, true); view.setUint16(22, 1, true);
  view.setUint32(24, rate, true); view.setUint32(28, rate * 2, true); view.setUint16(32, 2, true); view.setUint16(34, 16, true);
  tag(36,'data'); view.setUint32(40, targetSize * 2, true);
  for (let i = 0; i < targetSize; i++) {
    const start = i * ratio, at = Math.floor(start);
    let sample;
    if (ratio > 1) {
      const end = Math.min(size, start + ratio);
      let weighted = 0;
      for (let k = at; k < end; k++) weighted += mono[k] * (Math.min(k + 1, end) - Math.max(start, k));
      sample = weighted / (end - start);
    } else {
      sample = mono[at] + (mono[Math.min(size - 1, at + 1)] - mono[at]) * (start - at);
    }
    const limited = Math.max(-1, Math.min(1, sample));
    view.setInt16(44 + i * 2, Math.round(limited * (limited < 0 ? 32768 : 32767)), true);
  }
  return result;
}

function errorMessage(error) {
  return String(error?.message || error || 'The operation failed.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0, 420);
}

// Playback meter uses WebAudio's analyser on the existing media stream.
// It does not replace the output route or bypass the selected output device.
// If the WebView lacks captureStream, derive the envelope from the actual
// PCM WAV at the current playback position instead.
function parsePcmWave(wav){
  try {
    const view=ArrayBuffer.isView(wav)?new DataView(wav.buffer,wav.byteOffset,wav.byteLength):new DataView(wav);
    if(view.byteLength<44||view.getUint32(0)!==0x52494646||view.getUint32(8)!==0x57415645||view.getUint32(4,true)!==view.byteLength-8)return null;
    let format,data;
    for(let offset=12;offset+8<=view.byteLength;){
      const tag=view.getUint32(offset),size=view.getUint32(offset+4,true),start=offset+8;
      if(start+size>view.byteLength)return null;
      if(tag===0x666d7420&&size>=16&&view.getUint16(start,true)===1){
        if(format)return null;
        const channels=view.getUint16(start+2,true),rate=view.getUint32(start+4,true),align=view.getUint16(start+12,true);
        if(![1,2].includes(channels)||rate<8000||rate>48000||view.getUint16(start+14,true)!==16||align!==channels*2||view.getUint32(start+8,true)!==rate*align)return null;
        format={channels,rate,align};
      }
      if(tag===0x64617461){if(data)return null;data=new Uint8Array(view.buffer,view.byteOffset+start,size);}
      offset=start+size+(size%2);
    }
    if(!format||!data?.length||data.length%format.align)return null;
    return {...format,data,seconds:data.byteLength/(format.rate*format.align)};
  }catch{return null;}
}
function joinPcmWaves(packets){
  if(packets.length===1)return packets[0].wav;
  const {channels,rate,align}=packets[0].pcm;
  const size=packets.reduce((sum,packet)=>sum+packet.pcm.data.byteLength,0);
  const buffer=new ArrayBuffer(44+size),view=new DataView(buffer),bytes=new Uint8Array(buffer);
  const tag=(offset,value)=>[...value].forEach((letter,index)=>view.setUint8(offset+index,letter.charCodeAt(0)));
  tag(0,'RIFF');view.setUint32(4,36+size,true);tag(8,'WAVE');tag(12,'fmt ');view.setUint32(16,16,true);
  view.setUint16(20,1,true);view.setUint16(22,channels,true);view.setUint32(24,rate,true);
  view.setUint32(28,rate*align,true);view.setUint16(32,align,true);view.setUint16(34,16,true);
  tag(36,'data');view.setUint32(40,size,true);
  let offset=44;for(const packet of packets){bytes.set(packet.pcm.data,offset);offset+=packet.pcm.data.byteLength;}
  return bytes;
}
function pcmEnvelope(wav) {
  const pcm=parsePcmWave(wav);if(!pcm)return null;
  const view=new DataView(pcm.data.buffer,pcm.data.byteOffset,pcm.data.byteLength);
  return time=>{
    const from=Math.max(0,Math.floor(time*pcm.rate)*pcm.align);
    const end=Math.min(view.byteLength,from+Math.floor(pcm.rate*.045)*pcm.align);
    let sum=0,count=0;
    for(let i=from;i+1<end;i+=2){const sample=view.getInt16(i,true)/32768;sum+=sample*sample;count++;}
    return count?Math.sqrt(sum/count):0;
  };
}
function meterPlayback(audio,wav,session,version) {
  if(typeof requestAnimationFrame!=='function')return ()=>{};
  let source, analyser, silent, waveform, frame, stopped=false;
  const envelope=pcmEnvelope(wav);
  try{
    const stream=audio.captureStream?.();
    if(stream&&stream.getAudioTracks().length){
      source=session.context.createMediaStreamSource(stream);
      analyser=session.context.createAnalyser();
      analyser.fftSize=1024;
      waveform=new Float32Array(analyser.fftSize);
      silent=session.context.createGain();silent.gain.value=0;
      source.connect(analyser);analyser.connect(silent);silent.connect(session.context.destination);
    }
  }catch{
    try{source?.disconnect();analyser?.disconnect();silent?.disconnect();}catch{}
    source=analyser=silent=undefined;
  }
  const step=()=>{
    if(stopped||playback?.version!==version||audio.paused)return;
    let rms=0;
    if(analyser){
      analyser.getFloatTimeDomainData(waveform);
      let square=0;for(const value of waveform)square+=value*value;
      rms=Math.sqrt(square/waveform.length);
    }else if(envelope)rms=envelope(audio.currentTime||0);
    setVoiceLevel(Math.min(1,rms*4.5));
    frame=requestAnimationFrame(step);
  };
  frame=requestAnimationFrame(step);
  return ()=>{
    stopped=true;
    if(typeof cancelAnimationFrame==='function'&&frame!==undefined)cancelAnimationFrame(frame);
    try{source?.disconnect();analyser?.disconnect();silent?.disconnect();}catch{}
  };
}

function finishPlayedTurn(turn,stage='listening',message='Listening for your next turn.'){
  const session=turn.session;
  if(stage==='listening'){acknowledgeOpening(turn);session.lastFullyPlayedRequest=turn.id;}
  settleNativeTurn(session,stage==='listening'?'outputFinished':'stop',turn.id);
  if(stage==='listening'&&turn.endRequested===true){
    // Commit the spoken farewell before ending and saving the conversation.
    // If a fresh utterance interrupts the goodbye, its request supersedes it.
    void Promise.resolve(session.turnSettlement).then(()=>{
      if(capture===session&&session.lastRequestId===turn.id&&!session.segment&&!active&&!playback)stopAll();
    }).catch(()=>{if(capture===session)show('error','Could not close the call safely. Use End call.');});
    return;
  }
  if(session===capture&&!session.segment&&!active)show(stage,message);
}
async function playWave(wav, session, requestId, turn, onComplete, firstSequence=0) {
  if (session !== capture || (!ArrayBuffer.isView(wav) && !(wav instanceof ArrayBuffer)) || !wav.byteLength) return false;
  const uri = URL.createObjectURL(new Blob([wav], {type:'audio/wav'}));
  const audio = new Audio(uri);
  const version = ++outputRevision;
  playback = { audio, uri, version, requestId,turn };
  function complete(stage, message) {
    if (playback?.version !== version || session !== capture) return;
    stopAudio();
    if(onComplete){onComplete(stage,message);return;}
    finishPlayedTurn(turn,stage,message);
  }
  // 'playing' is emitted only when the media actually starts, unlike the
  // returned play() promise or the completion of synthesis.
  audio.addEventListener('playing', () => {
    if(session!==capture||playback?.version!==version)return;
    beganPhrase(turn,firstSequence);
    if(!turn.firstPlaying){turn.firstPlaying=true;feedbackLatency(turn,session);}
    playback.meter=meterPlayback(audio,wav,session,version);
  }, {once:true});
  audio.addEventListener('ended', () => complete('listening','Listening for your next turn.'), {once:true});
  audio.addEventListener('error', () => complete('error','The reply audio could not play. Your microphone is still active.'), {once:true});
  try {
    if (typeof audio.setSinkId === 'function' && ui.output.value !== 'default') await audio.setSinkId(ui.output.value);
    if (session !== capture || playback?.version !== version) return false;
    await audio.play();
    if (session !== capture || playback?.version !== version) return false;
    show('speaking',session.lastLatencyMs === undefined ? 'Playing the reply. Speak to interrupt, or choose Stop.' : `Speaking · First audio ${(session.lastLatencyMs / 1000).toFixed(2)} s after speech.`);
    return true;
  } catch (error) {
    complete('error', errorMessage(error));
    return true;
  }
}

function clearPlayoutTimer(turn){
  if(turn?.bufferTimer!==undefined&&turn.bufferTimer!==null){
    if(typeof clearTimeout==='function')clearTimeout(turn.bufferTimer);
    turn.bufferTimer=null;
  }
}
function acknowledgeOpening(turn){
  if(turn.opening&&turn.openingText&&!turn.openingCaptionShown){
    turn.openingCaptionShown=true;
    liveReply(turn,{finalText:turn.openingText,modelLabel:turn.modelLabel});
  }
}
function failPlayout(turn,message){
  if(active!==turn)return;
  if(turn.phrases?.size)liveReply(turn,{interrupted:true});
  clearPlayoutTimer(turn);active=undefined;stopAudio();
  settleNativeTurn(turn.session,'stop',turn.id,{playedThrough:turn.playedThrough||0});
  if(turn.opening){show('listening','Opening greeting unavailable. Microphone active.');return;}
  show('error',message);
}
function streamingBlock(turn){
  const first=turn.chunks.get(turn.nextSequence);
  if(!first)return null;
  if(!first.streaming||!first.pcm)return {wav:first.wav,count:1};
  const packets=[first];let duration=first.pcm.seconds;
  const initial=turn.completedBlocks===0;
  const slow=turn.packetRate!==null&&turn.packetRate<.9;
  // Small PCM packets should not each incur a new media element, sink
  // change, and WAV decode. Start with a short bounded prebuffer; later
  // stitch larger blocks, increasing the target after a real underrun.
  const target=initial?(slow?.58:.42):Math.min(1.35,(slow?.88:.60)+Math.min(.4,turn.underruns*.16));
  const waitLimit=initial?(slow?340:250):Math.min(550,330+turn.underruns*70);
  let boundary=false;
  while(duration<target+0.42&&duration<1.65){
    if(turn.phrases?.has(turn.nextSequence+packets.length)){boundary=true;break;}
    const next=turn.chunks.get(turn.nextSequence+packets.length);
    if(!next)break;
    if(!next.streaming||!next.pcm||next.pcm.rate!==first.pcm.rate||next.pcm.channels!==first.pcm.channels){boundary=true;break;}
    if(duration+next.pcm.seconds>1.85)break;
    packets.push(next);duration+=next.pcm.seconds;
  }
  const final=turn.expectedChunks!==null&&turn.nextSequence+packets.length>=turn.expectedChunks;
  const now=monotonicNow();
  if(turn.bufferSince===null)turn.bufferSince=now;
  const waiting=now-turn.bufferSince;
  if(duration<target&&!final&&!boundary&&waiting<waitLimit&&typeof setTimeout==='function'){
    clearPlayoutTimer(turn);
    turn.bufferTimer=setTimeout(()=>{turn.bufferTimer=null;pumpStream(turn);},Math.max(1,waitLimit-waiting));
    return null;
  }
  return {wav:joinPcmWaves(packets),count:packets.length};
}
// Schedule decoded PCM against the AudioContext clock, rather than tearing
// down a media element on every network packet. All contiguous packets share
// one output graph and are queued ahead of the DAC without HTML audio gaps.
function startPcmPlayout(turn){
  const context=turn.session.context;
  if(!turn.session.pcmOutput||typeof context.createBuffer!=='function'||typeof context.createBufferSource!=='function')return null;
  let analyser,gain;
  try{
    gain=context.createGain?.();if(gain){gain.gain.value=1;gain.connect(context.destination);}
    analyser=context.createAnalyser?.();
    if(analyser){analyser.fftSize=1024;analyser.connect(gain||context.destination);}
  }catch{analyser=null;}
  const lane={pcm:true,turn,requestId:turn.id,version:++outputRevision,sources:new Set(),nextTime:context.currentTime+.035,
    scheduled:false,waiting:false,analyser,gain,startTimer:null,captionTimers:new Set()};
  playback=lane;
  if(analyser&&typeof requestAnimationFrame==='function'){
    let frame;const levels=new Float32Array(analyser.fftSize);
    const step=()=>{
      if(playback!==lane)return;
      analyser.getFloatTimeDomainData(levels);
      let energy=0;for(const value of levels)energy+=value*value;
      setVoiceLevel(Math.min(1,Math.sqrt(energy/levels.length)*4.5));
      frame=requestAnimationFrame(step);
    };
    frame=requestAnimationFrame(step);
    lane.meter=()=>{if(frame!==undefined&&typeof cancelAnimationFrame==='function')cancelAnimationFrame(frame);};
  }
  return lane;
}
function pumpPcm(turn,lane){
  if(active!==turn||capture!==turn.session||playback!==lane)return;
  const context=turn.session.context;
  // After genuine starvation, accumulate the same bounded adaptive buffer
  // used for startup before resuming; never launch a separate media player.
  if(!lane.sources.size&&turn.expectedChunks!==null&&turn.nextSequence===turn.expectedChunks){
    stopAudio();active=undefined;finishPlayedTurn(turn);return;
  }
  if(lane.waiting){
    if(!streamingBlock(turn))return;
    lane.waiting=false;lane.nextTime=context.currentTime+.035;
  }
  clearPlayoutTimer(turn);turn.bufferSince=null;
  try{
    while(turn.chunks.has(turn.nextSequence)){
      const sequence=turn.nextSequence,packet=turn.chunks.get(sequence), pcm=packet.pcm;
      if(!pcm)throw Error('An audio packet was not valid PCM.');
      const frames=pcm.data.byteLength/pcm.align;
      const buffer=context.createBuffer(pcm.channels,frames,pcm.rate);
      const raw=new DataView(pcm.data.buffer,pcm.data.byteOffset,pcm.data.byteLength);
      for(let channel=0;channel<pcm.channels;channel++){
        const samples=buffer.getChannelData(channel);
        for(let i=0;i<frames;i++)samples[i]=raw.getInt16(i*pcm.align+channel*2,true)/32768;
      }
      const node=context.createBufferSource();node.buffer=buffer;
      node.connect(lane.analyser||lane.gain||context.destination);
      const when=Math.max(lane.nextTime,context.currentTime+.008);
      if(lane.scheduled&&when>lane.nextTime+.025&&!turn.starved){turn.underruns++;turn.starved=true;}
      lane.nextTime=when+frames/pcm.rate;
      lane.sources.add(node);
      node.onended=()=>{
        lane.sources.delete(node);try{node.disconnect();}catch{}
        if(playback!==lane||active!==turn||capture!==turn.session)return;
        completedPacket(turn,sequence);
        if(!lane.sources.size){
          if(turn.expectedChunks!==null&&turn.nextSequence===turn.expectedChunks){
            stopAudio();active=undefined;finishPlayedTurn(turn);return;
          }
          if(!turn.starved){turn.underruns++;turn.starved=true;}
          lane.waiting=true;setVoiceLevel(0);show('thinking','Buffering the next part of the reply.');
        }
        pumpPcm(turn,lane);
      };
      node.start(when);
      if(turn.phrases?.has(sequence)){
        const timer=setTimeout(()=>{lane.captionTimers.delete(timer);if(playback===lane&&active===turn)beganPhrase(turn,sequence);},Math.max(0,(when-context.currentTime)*1000));
        lane.captionTimers.add(timer);
      }
      if(!lane.scheduled){
        lane.scheduled=true;
        const delay=Math.max(0,(when-context.currentTime)*1000);
        lane.startTimer=setTimeout(()=>{
          lane.startTimer=null;
          if(playback!==lane||active!==turn)return;
          show('speaking','Playing the reply. Speak to interrupt, or choose Stop.');
          if(!turn.firstPlaying){turn.firstPlaying=true;feedbackLatency(turn,turn.session);}
        },delay);
      }else if(lane.waiting===false&&turn.starved){turn.starved=false;show('speaking','Playing the reply.');}
      turn.queuedBytes-=packet.wav.byteLength;turn.chunks.delete(turn.nextSequence);
      turn.nextSequence++;turn.playingThrough=turn.nextSequence;turn.completedBlocks++;
    }
    if(!lane.sources.size&&turn.expectedChunks!==null&&turn.nextSequence===turn.expectedChunks){
      stopAudio();active=undefined;finishPlayedTurn(turn);
    }
  }catch(error){failPlayout(turn,errorMessage(error));}
}
function pumpStream(turn) {
  const {session,id}=turn;
  if(active!==turn || session!==capture) return;
  if(playback?.pcm&&playback.turn===turn){pumpPcm(turn,playback);return;}
  if(playback)return;
  const block=streamingBlock(turn);
  if(block&&turn.chunks.get(turn.nextSequence)?.pcm&&session.pcmOutput){
    const lane=startPcmPlayout(turn);
    if(lane){pumpPcm(turn,lane);return;}
  }
  if(block) {
    clearPlayoutTimer(turn);turn.bufferSince=null;
    const start=turn.nextSequence,end=start+block.count;
    for(let seq=start;seq<end;seq++){
      turn.queuedBytes-=turn.chunks.get(seq)?.wav.byteLength||0;
      turn.chunks.delete(seq);
    }
    // A duplicated event for a packet already merged into this in-flight
    // block must not re-enter the queue.
    turn.playingThrough=end;turn.starved=false;
    void playWave(block.wav,session,id,turn,(stage,message)=>{
      if(active!==turn || session!==capture)return;
      if(stage==='error'){failPlayout(turn,message);return;}
      for(let seq=start;seq<end;seq++)completedPacket(turn,seq);
      turn.nextSequence=end;turn.completedBlocks++;
      if(!turn.chunks.has(end)&&(turn.expectedChunks===null||end<turn.expectedChunks)&&!turn.starved){
        turn.starved=true;turn.underruns++;
      }
      pumpStream(turn);
      if(!playback && active===turn)show('thinking','Buffering the next part of the reply.');
    },start).then(ok=>{
      if(!ok && active===turn && session===capture && !playback)failPlayout(turn,'A reply audio chunk was invalid.');
    });
    return;
  }
  if(turn.expectedChunks!==null && turn.nextSequence===turn.expectedChunks){
    clearPlayoutTimer(turn);active=undefined;
    finishPlayedTurn(turn);
  }
}

function prepareDuringPause(session,segment){
  if(!speechEngineNative||!api?.prepareAsr||session!==capture||session.muted||
      segment.overlap||segment.prefetchStarted||session.prefetchPending||segment.voiced<.23||segment.silence<.20)return;
  // Predict exactly the WAV that submit() will produce if the speaker has
  // finished. Do not remove frames from the live segment.
  let stop=segment.parts.length,silence=segment.silence;
  for(let i=segment.trailingFrames.length-1;i>=0;i--){
    const duration=segment.trailingFrames[i];
    if(silence-duration<tailSeconds)break;
    stop--;silence-=duration;
  }
  const wav=wavFromChunks(segment.parts.slice(0,stop),session.context.sampleRate);
  segment.prefetchStarted=true;session.prefetchPending=true;
  const revision=segment.pauseRevision||0,requestId=crypto.randomUUID();
  void api.prepareAsr({requestId,wav}).then(result=>{
    if(session===capture&&session.segment===segment&&!session.muted&&(segment.pauseRevision||0)===revision){
      segment.endpointUnfinished=unfinishedThought(result?.transcript);
      segment.endpointNarrative=narrativePause(result?.transcript,segment.voiced);
    }
  }).catch(()=>undefined).finally(()=>{session.prefetchPending=false;});
}

async function openingGreeting(session){
  if(session!==capture||session.openingStarted||typeof api?.companionGreet!=='function')return;
  session.openingStarted=true;
  // Do not speak over someone who began talking during the start cue.
  if(session.segment||active||playback||session.muted)return;
  const id='greet-'+crypto.randomUUID(),now=monotonicNow();
  const turn={id,session,opening:true,captionShown:true,speechEndedAt:now,chunks:new Map(),nextSequence:0,playingThrough:0,
    expectedChunks:null,queuedBytes:0,completedBlocks:0,bufferSince:null,bufferTimer:null,underruns:0,starved:false,
    packetRate:null,lastPacketAt:null,lastPacketSequence:-1,firstPlaying:false,phase:'synthesizing',submittedAt:now,requestAt:now};
  session.lastRequestId=id;
  active=turn;
  show('synthesizing','Generating a short opening greeting.');
  try{
    if(session.turnSettlement)await session.turnSettlement;
    if(active!==turn||session!==capture)return;
    const reply=await api.companionGreet({requestId:id});
    if(active!==turn||session!==capture)return;
    if(!Number.isSafeInteger(reply?.chunks)||reply.chunks<=0||reply.chunks>4096){
      active=undefined;settleNativeTurn(session,'stop',id);show('listening','Microphone active. Speak when ready.');return;
    }
    turn.openingText=typeof reply.reply==='string'?reply.reply.slice(0,200):'';turn.modelLabel=reply.modelLabel;
    if(turn.phrases?.size)liveReply(turn);
    turn.expectedChunks=reply.chunks;
    pumpStream(turn);
  }catch{
    if(active===turn&&session===capture){
      clearPlayoutTimer(turn);active=undefined;stopAudio();settleNativeTurn(session,'stop',id);
      show('listening','Opening greeting unavailable. Microphone active.');
    }
  }
}

async function submit(session, segment) {
  if (session !== capture) return;
  const previewCancelled=cancelPreview(session);
  if (segment.voiced < minSpeechSeconds) { if(!active&&!playback)show('listening','Microphone active. Speak when ready.'); return; }
  // Whisper does not need the full endpoint wait as input. Keep a short
  // tail for consonants, and trim only whole trailing silent frames.
  while (segment.trailingFrames.length && segment.silence - segment.trailingFrames.at(-1) >= tailSeconds) {
    segment.parts.pop();
    const removed=segment.trailingFrames.pop();
    segment.silence -= removed;
    segment.length -= removed;
  }
  const wav = wavFromChunks(segment.parts, session.context.sampleRate);
  const id = crypto.randomUUID();
  if(segment.overlap && typeof api?.probeInterruption==='function'){
    const candidate={segment,id};session.overlapProbe=candidate;
    let accepted=false;
    try{accepted=await api.probeInterruption({requestId:id,wav})===true;}catch{/* Fail closed: no speculative interruption. */}
    if(session!==capture||session.overlapProbe!==candidate||session.muted)return;
    session.overlapProbe=null;
    if(!accepted){
      // A clause that has not yet made sense may be the first part of the
      // next utterance. Keep its audio briefly, not as a recorded final turn.
      session.unfinishedOverlap=segment;
      if(!active&&!playback&&!session.segment)show('listening','Microphone active. Speak when ready.');
      return;
    }
    // A validated intervention, not an audio peak, is now allowed to interrupt.
    if(active||playback)stopTurn(false,session);
  }
  const turn = {id, session, captionShown:false, speechEndedAt: segment.lastVoicedAt, chunks:new Map(), nextSequence:0, playingThrough:0, expectedChunks:null, queuedBytes:0, completedBlocks:0, bufferSince:null, bufferTimer:null, underruns:0, starved:false, packetRate:null, lastPacketAt:null, lastPacketSequence:-1, firstPlaying:false, phase:"transcribing", submittedAt:monotonicNow(), resumeSegment:segment};
  session.lastLatencyMs = undefined;
  session.lastRequestId = id;
  active = turn;
  show('transcribing','Sending this utterance to the local voice pipeline.');
  try {
    if(session.turnSettlement) await session.turnSettlement;
    await previewCancelled;
    if (active !== turn || session !== capture) return;
    turn.requestAt=monotonicNow();
    const reply = await api.talk({ wav, requestId:id });
    if (active !== turn || session !== capture) return;
    turn.endRequested=reply?.endCall===true;
    if(!turn.captionShown)append('user', reply?.transcript);
    if(turn.phrases?.size){turn.modelLabel=reply?.modelLabel||turn.modelLabel;liveReply(turn);}
    else liveReply(turn,{finalText:reply?.reply,modelLabel:reply?.modelLabel});
    if(Number.isSafeInteger(reply?.chunks) && reply.chunks>0) {
      if(reply.chunks>4096){failPlayout(turn,'The reply exceeded the local audio packet limit.');return;}
      turn.expectedChunks=reply.chunks;
      pumpStream(turn);
      return;
    }
    active = undefined;
    if (!await playWave(reply?.wav, session, id, turn) && session === capture && !session.segment && !active && !playback) {
      if(reply?.reply) settleNativeTurn(session,'stop',id);
      show('listening', reply?.transcript ? 'Listening for your next turn.' : 'No speech recognized. Listening again.');
    }
  } catch (error) {
    if (active === turn && session === capture) {
      clearPlayoutTimer(turn);active = undefined;
      stopAudio();
      settleNativeTurn(session,'stop',id);
      show('error', errorMessage(error));
    }
  }
}

// Optional true interim ASR is deliberately bounded and only starts when
// captions are visible. Preview text is never appended to History or final
// transcript; the authoritative turn still comes from the normal Talk path.
function previewState(session){
  return session.preview||(session.preview={epoch:0,pending:false,lastStarted:-Infinity,cancelPromise:null,cancelSent:false});
}
function clearPartialCaption(){
  if(ui['live-caption-speaker'].dataset.partial!=='true')return;
  ui['live-caption-speaker'].dataset.partial='false';
  ui['live-caption-speaker'].textContent='Live captions';
  ui['live-caption-text'].textContent='Listening… Completed phrases will appear here.';
  ui['transcript-empty'].hidden=ui['transcript-list'].childElementCount>0;
}
function cancelPreview(session){
  if(!session)return Promise.resolve();
  const state=previewState(session);
  state.epoch++;
  clearPartialCaption();
  if(state.pending&&!state.cancelSent){
    state.cancelSent=true;
    try{state.cancelPromise=Promise.resolve(api?.cancelCaptionPreview?.()).catch(()=>undefined);}
    catch{state.cancelPromise=Promise.resolve();}
  }
  return state.cancelPromise||Promise.resolve();
}
function maybePreview(session,segment){
  if(!captionsVisible||session!==capture||session.muted||typeof api?.captionPreview!=='function'||segment.overlap||active||playback||segment.voiced<2.5)return;
  const state=previewState(session),now=monotonicNow();
  if(state.pending||now-state.lastStarted<3000)return;
  // Keep at most eight seconds of real samples, taking the recent portion
  // of a longer sentence. No silence-only or synthetic transcript requests.
  const parts=[];
  let frames=0,limit=session.context.sampleRate*8;
  for(let i=segment.parts.length-1;i>=0&&frames<limit;i--){
    const part=segment.parts[i],remaining=limit-frames;
    parts.unshift(part.length<=remaining?part:part.subarray(part.length-remaining));
    frames+=Math.min(part.length,remaining);
  }
  const requestId=crypto.randomUUID(),epoch=++state.epoch;
  state.pending=true;state.lastStarted=now;state.cancelSent=false;state.cancelPromise=null;
  const work=async()=>{
    try{
      if(session!==capture||session.segment!==segment||state.epoch!==epoch||!captionsVisible||session.muted)return;
      const result=await api.captionPreview({requestId,wav:new Uint8Array(wavFromChunks(parts,session.context.sampleRate))});
      if(session!==capture||session.segment!==segment||state.epoch!==epoch||!captionsVisible||session.muted||result?.requestId!==requestId)return;
      const text=typeof result.transcript==='string'?result.transcript.trim().slice(0,8000):'';
      if(text){
        ui['live-caption-speaker'].dataset.partial='true';
        ui['live-caption-speaker'].textContent=segment.length>8?'Interim · new speech':'Interim · not saved';
        ui['live-caption-text'].textContent=text;
        ui['transcript-empty'].hidden=true;
        if(captionFollow)scrollCaptionLatest();
      }
    }catch{/* Preview is best-effort; final recognition remains authoritative. */}
    finally{state.pending=false;state.cancelSent=false;state.cancelPromise=null;}
  };
  void Promise.resolve().then(work);
}

const filterFrameSize=480,filterDelay=1440,filterQueueLimit=1920;
function reportFilterFallback(session,state,unprocessed){
  if(session!==capture||session.filter!==state)return;
  session.filter=null;state.epoch++;state.pending=[];
  ui['noise-suppression-status'].textContent='DeepFilterNet3 unavailable or busy; using WebRTC noise reduction.';
  for(const track of session.stream.getAudioTracks()){try{void Promise.resolve(track.applyConstraints?.({noiseSuppression,echoCancellation:true,autoGainControl:true})).catch(()=>undefined);}catch{/* Continue with raw capture if the device rejects a constraint. */}}
  if(session.muted)return;
  const raw=[...state.tail,...unprocessed];state.tail=[];
  for(let i=0;i<raw.length;i+=filterFrameSize)captureFrame(session,Float32Array.from(raw.slice(i,i+filterFrameSize)));
}
function resetCaptureFilter(session){
  const state=session.filter;if(!state)return;
  state.epoch++;state.pending=[];state.tail=[];state.inflight=[];state.resetting=true;
  // Wait for the old request to complete and discard its output before
  // resetting state; no frames from before mute can reach the new turn.
  const old=state.job;
  state.job=Promise.resolve(old).catch(()=>undefined).then(()=>api.denoiseCapture([],true)).then(()=>{
    if(session!==capture||session.filter!==state)return;state.resetting=false;state.busy=false;state.job=null;
  }).catch(()=>reportFilterFallback(session,state,[]));
}
function drainCaptureFilter(session,state){
  if(session!==capture||session.filter!==state||session.muted||state.resetting||state.busy||state.pending.length<filterFrameSize)return;
  const count=Math.min(2,Math.floor(state.pending.length/filterFrameSize))*filterFrameSize;
  const batch=state.pending.splice(0,count),epoch=state.epoch;state.busy=true;state.inflight=batch;
  state.job=Promise.resolve(api.denoiseCapture(batch)).then(output=>{
    if(session!==capture||session.filter!==state||state.epoch!==epoch||session.muted)return;
    if(!Array.isArray(output)||output.length!==batch.length||output.some(value=>!Number.isFinite(value)))throw Error('Invalid denoiser output');
    state.tail=[...state.tail,...batch].slice(-filterDelay);
    for(let i=0;i<output.length;i+=filterFrameSize)captureFrame(session,Float32Array.from(output.slice(i,i+filterFrameSize)));
    state.busy=false;state.job=null;state.inflight=[];drainCaptureFilter(session,state);
  }).catch(()=>{if(session===capture&&session.filter===state&&state.epoch===epoch)reportFilterFallback(session,state,[...batch,...state.pending]);});
}
function processCaptureInput(session,input){
  if(session!==capture||session.muted)return;
  const state=session.filter;if(!state){captureFrame(session,input);return;}
  if(state.resetting)return;
  state.pending.push(...input);
  // A bounded queue prevents background DSP from building a delayed backlog.
  // On overload, replay the in-flight and queued raw samples once, preserving
  // the timeline without waiting for the delayed worker.
  if(state.pending.length>filterQueueLimit){reportFilterFallback(session,state,[...(state.inflight||[]),...state.pending]);return;}
  drainCaptureFilter(session,state);
}
function captureFrame(session, input) {
  if (session !== capture || session.muted) return;
  const dt = input.length / session.context.sampleRate;
  let square = 0;
  for (const value of input) square += value * value;
  const rms = Math.sqrt(square / input.length);
  const level=inputLevel(rms);
  // Raw input feedback remains independent of the bot's playback animation.
  // This meter never acquires the microphone by itself.
  ui['mic-input-level'].value=level;
  if(!playback&&!active)setVoiceLevel(level);
  // Adaptive hysteresis: quiet syllables stay inside a turn. A separate
  // stricter onset while playback is active guards against echo/barge-in.
  const threshold=voiceThreshold(session.floor,!!session.segment,!!playback);
  const {voiced,started}=trackVoice(session,input,session.context.sampleRate,rms,{threshold,playing:!!playback,inTurn:!!session.segment,shape:noiseSuppression});
  const part = new Float32Array(input);
  if (!session.segment) {
    session.preroll.push({ part, dt });
    session.prerollTime += dt;
    while (session.prerollTime > preRollSeconds + dt && session.preroll.length > 1) {
      session.prerollTime -= session.preroll.shift().dt;
    }
    if (voiced) session.lastVoicedAt = monotonicNow();
    if (!started) return;
    // If the speaker resumes just after endpoint detection but before ASR
    // completes, this was likely a hesitation rather than a new request.
    // Cancel the provisional turn and re-submit both speech parts together.
    const previous=active;
    const probing=session.overlapProbe?.segment||session.unfinishedOverlap;
    const canJoin=segment=>segment&&session.lastVoicedAt-segment.lastVoicedAt<1800&&segment.length+session.prerollTime<maxSeconds-1;
    const resume=canJoin(probing)?probing:
      (previous?.phase==='transcribing' && !previous.captionShown && !playback && canJoin(previous.resumeSegment)
      ? previous.resumeSegment : undefined);
    // New speech supersedes an unfinished probe; its recorded prefix is retained.
    session.overlapProbe=null;session.unfinishedOverlap=null;
    const semantic=typeof api!=='undefined'&&typeof api?.probeInterruption==='function';
    const overlap=semantic&&!!(probing||active||playback)&&!(resume&&resume===previous?.resumeSegment);
    if(!overlap)stopTurn();
    session.segment = {
      overlap,
      parts:[...(resume?.parts||[]),...session.preroll.map(frame => frame.part)],
      length:(resume?.length||0)+session.prerollTime, voiced:(resume?.voiced||0)+session.onset,
      silence:0, pauseBudget:(resume?.pauseBudget||0)+(resume?.silence||0), trailingFrames:[], lastVoicedAt:session.lastVoicedAt,
    };
    session.preroll=[]; session.prerollTime=0;
    // This is the same utterance: transfer verified history instead of losing
    // its next 38ms while the new segment re-primes. End/mute still reset.
    if(session.voiceHistory)session.voiceHistory.inTurn=true;session.onset=0;session.aboveRun=0;
    if(!overlap)show('recording','Recording this utterance.');
    return;
  }
  const segment = session.segment;
  segment.parts.push(part);
  segment.length += dt;
  if (voiced) {
    if (segment.silence > .12) segment.pauseBudget += segment.silence * .35;
    if(segment.silence>0&&segment.prefetchStarted){segment.pauseRevision=(segment.pauseRevision||0)+1;segment.prefetchStarted=false;segment.endpointUnfinished=false;segment.endpointNarrative=false;}
    segment.voiced += dt;
    segment.silence = 0;
    segment.trailingFrames = [];
    segment.lastVoicedAt = monotonicNow();
  } else {
    segment.silence += dt;
    segment.trailingFrames.push(dt);
  }
  if(!voiced)prepareDuringPause(session,segment);
  if (segment.length >= maxSeconds || segment.silence >= endSilenceSeconds(segment)) {
    session.segment = undefined;
    resetVoiceHistory(session);
    void submit(session, segment);
  }else if(voiced)maybePreview(session,segment);
}

async function start() {
  if (discordPresentation() || !api?.talk || !media?.getUserMedia || starting || capture) return;
  if(supportsCompanion&&companionPhase!=='ready'){void prepareCompanion();return;}
  const contextType = window.AudioContext || window.webkitAudioContext;
  if (!contextType) { show('error','Audio capture is not available in this browser.'); return; }
  const token = ++generation;
  starting = true;speechEngineNative=false;ui['voice-engine-label'].textContent='Voice synthesis: waiting for audio';
  show('warming','Starting call. Microphone still off.');
  startRingback();
  let context, stream, session;
  try {
    context = new contextType();
    const resumed = context.resume();
    void resumed.catch(() => undefined);
    const requestDenoise=noiseSuppression&&preferDeepFilter&&context.sampleRate===48000&&typeof api?.denoiseCapture==='function';
    const captureInfo=await api.armCapture?.(speechLanguage==='auto'?null:speechLanguage,requestDenoise);
    const denoiseReady=requestDenoise&&captureInfo?.denoiseReady===true;
    const audio=selectedAudioConstraints(denoiseReady);
    if (token !== generation) { void context.close().catch(() => undefined); return; }
    if(supportsCompanion){companionNonce=null;companionPhase='cold';}
    stopRingback();
    show('warming','Requesting microphone access.');
    stream = await media.getUserMedia({ audio, video:false });
    if (token !== generation) { dispose({context,stream}); return; }
    await resumed;
    if (token !== generation) { dispose({context,stream}); return; }
    // Chromium's time-domain callback keeps this pilot self-contained; a future AudioWorklet can take over capture.
    const source = context.createMediaStreamSource(stream), processor = context.createScriptProcessor(512,1,1);
    const mute = context.createGain();
    mute.gain.value = 0;
    const selectedOutput=ui.output.value!=='default'?ui.output.value:getSelection('output');
    let pcmOutput=typeof context.createBuffer==='function'&&typeof context.createBufferSource==='function';
    if(pcmOutput&&selectedOutput!=='default'){
      if(typeof context.setSinkId==='function'){
        try{await context.setSinkId(selectedOutput);}catch{pcmOutput=false;}
      }else pcmOutput=false;
    }
    if(token!==generation){dispose({context,stream,source,processor,mute});return;}
    session = { context, stream, source, processor, mute, pcmOutput, floor:.0015, preroll:[], prerollTime:0, onset:0, muted:false,filter:denoiseReady?{pending:[],inflight:[],tail:[],epoch:0,busy:false,resetting:false,job:null}:null };
    capture = session;
    reportNoiseSettings(stream,denoiseReady);
    processor.onaudioprocess = event => processCaptureInput(session,event.inputBuffer.getChannelData(0));
    source.connect(processor);
    processor.connect(mute);
    mute.connect(context.destination);
    for (const track of stream.getAudioTracks()) track.addEventListener('ended', () => {
      if (capture === session) { stopAll(); show('error','The microphone disconnected. Select a device and choose Talk.'); }
    }, {once:true});
    starting = false;
    show('listening','Microphone active. Speak when ready.');
    playCallCue('start',context);
    if(typeof api?.companionGreet==='function'){
      // Keep the 150-ms start cue clear of fast local TTS and let the person
      // interrupt immediately. Nothing happens if the call closes first.
      if(callSoundsEnabled&&typeof context.createOscillator==='function')setTimeout(()=>{if(session===capture)void openingGreeting(session);},165);
      else void openingGreeting(session);
    }
    void refreshDevices().catch(() => undefined);
  } catch (error) {
    if (stream && context) dispose(session || {context,stream});
    else if (context?.state !== 'closed') void context?.close().catch(() => undefined);
    if (token !== generation) return;
    stopRingback();
    void api?.disarmCapture?.().catch(() => undefined);
    capture = undefined;
    starting = false;
    if(supportsCompanion){cancelCompanion();companionPhase='error';}
    if(supportsCompanion&&errorMessage(error).includes('Companion preparation expired')){
      // A stale native slot is explicitly re-prepared before any later call.
      // Do not request microphone access or secretly warm as part of Call.
      void prepareCompanion();return;
    }
    if (error?.name === 'OverconstrainedError' || error?.name === 'NotFoundError') {
      ui.microphone.value = 'default';
      saveSelection('microphone','default');
    }
    show('error', errorMessage(error));
  }
}

ui.talk.addEventListener('click',()=>{if(starting||capture||active||playback)stopAll(true);else void start();});
ui['mute-mic'].addEventListener('click',toggleMute);
ui['caption-scroll'].addEventListener('scroll',updateCaptionScroll,{passive:true});
for(const type of ['wheel','touchstart','pointerdown','keydown'])ui['caption-scroll'].addEventListener(type,()=>{captionAutoUntil=0;},{passive:true});
ui['caption-follow'].addEventListener('click',()=>{captionFollow=true;scrollCaptionLatest(true);});
syncCaptions();
function clearTranscript(){
  discordCaptionPreviews.clear();
  ui['transcript-list'].replaceChildren();
  ui['transcript-empty'].hidden = false;
  ui.clear.disabled = true;
  ui['live-caption-speaker'].dataset.partial='false';
  ui['live-caption-speaker'].textContent='Live captions';
  ui['live-caption-text'].textContent='Completed phrases will appear here.';
  captionFollow=true;scrollCaptionLatest();
}
ui.clear.addEventListener('click',clearTranscript);
ui.microphone.addEventListener('change', () => {
  if(micTest||micTestPending)stopMicTest();
  saveSelection('microphone',ui.microphone.value);
  if (capture || starting) { stopAll(); void start(); }
});
ui.output.addEventListener('change', () => {
  saveSelection('output',ui.output.value);
  if(capture?.pcmOutput&&typeof capture.context.setSinkId==='function'){
    void capture.context.setSinkId(ui.output.value==='default'?'':ui.output.value).catch(error=>{if(capture)show('error',errorMessage(error));});
  }
  if (playback?.audio?.setSinkId) {
    void playback.audio.setSinkId(ui.output.value).catch(error => {
      if (capture) show('error', errorMessage(error));
    });
  }
});
media?.addEventListener?.('devicechange', () => { void refreshDevices().catch(() => undefined); });
const unsub = api?.onStatus?.(event => {
  if (!active || active.id !== event?.requestId) return;
  if(event.stage==='corrected'){
    const entry=active.userCaptionEntry;
    if(entry?.row?.isConnected&&typeof event.message==='string'&&event.message.trim()){
      const raw=entry.text.textContent;
      setCaptionText(entry,event.message.trim(),false);
      entry.row.dataset.corrected='true';
      entry.text.title=raw;
      if(ui['transcript-list'].lastElementChild===entry.row)ui['live-caption-text'].textContent=entry.text.textContent;
    }
    return;
  }
  if(!Object.hasOwn(stages,event.stage))return;
  active.phase=event.stage;
  if(event.stage==='thinking'&&active.asrDoneAt==null)active.asrDoneAt=monotonicNow();
  if(event.stage==='synthesizing'&&active.synthesisAt==null)active.synthesisAt=monotonicNow();
  if(event.stage==='thinking'&&typeof event.message==='string'&&!active.captionShown){
    active.userCaptionEntry=append('user',event.message);
    active.captionShown=true;
  }
  if(!playback)show(event.stage, stages[event.stage]);
});
const unsubPhrases=api?.onReplyPhrase?.(event=>{
  const turn=active;
  if(!turn||turn.id!==event?.requestId||!Number.isSafeInteger(event.firstSequence)||event.firstSequence<0||event.firstSequence>=4096||typeof event.text!=='string'||!event.text.trim())return;
  const pieces=turn.phrases||(turn.phrases=new Map());
  const first=event.firstSequence,existing=pieces.get(first);
  pieces.set(first,{firstSequence:first,endSequence:Number.isSafeInteger(event.endSequence)&&event.endSequence>first&&event.endSequence<=4096?event.endSequence:existing?.endSequence,text:event.text.trim().slice(0,8000)});
  if(typeof event.modelLabel==='string'&&event.modelLabel.trim())turn.modelLabel=event.modelLabel;
  if(first<=(turn.startedThrough??-1))liveReply(turn);
});
const unsubChunks=api?.onAudioChunk?.(event=>{
  const turn=active;
  if(!turn || event.requestId!==turn.id || !Number.isSafeInteger(event.sequence) || event.sequence<Math.max(turn.nextSequence,turn.playingThrough) || event.sequence>=4096 || !event.wav?.byteLength)return;
  if(turn.chunks.has(event.sequence))return;
  if(turn.queuedBytes+event.wav.byteLength>32*1024*1024){failPlayout(turn,'The reply exceeded the local audio buffer limit.');return;}
  const pcm=parsePcmWave(event.wav);
  const streaming=event.streaming===true||(event.streaming!==false&&!!pcm&&pcm.seconds<.7);
  if(streaming&&pcm&&event.sequence>turn.lastPacketSequence){
    const now=monotonicNow();
    if(turn.lastPacketAt!==null){
      const interval=Math.max(.025,(now-turn.lastPacketAt)/1000),speed=Math.min(4,Math.max(.1,pcm.seconds/interval));
      turn.packetRate=turn.packetRate===null?speed:turn.packetRate*.7+speed*.3;
    }
    turn.lastPacketAt=now;turn.lastPacketSequence=event.sequence;
  }
  if(turn.firstAudioAt==null)turn.firstAudioAt=monotonicNow();
  turn.chunks.set(event.sequence,{wav:event.wav,pcm,streaming});turn.queuedBytes+=event.wav.byteLength;
  pumpStream(turn);
});
const unsubSpeechEngine=api?.onSpeechEngine?.(label=>{if((starting||capture)&&typeof label==='string'){speechEngineNative=label.startsWith('Qwen3-ASR Native');ui['speech-engine-label'].textContent='Speech recognition: '+label.slice(0,160);}});
const unsubVoiceEngine=api?.onVoiceEngine?.(label=>{if((starting||capture)&&typeof label==='string')ui['voice-engine-label'].textContent='Voice synthesis: '+label.slice(0,160);});
const unsubTrayStop = api?.onStopListening?.(() => {stopMicTest();if(capture||starting||active||playback)stopAll();else{cancelCompanion();show('idle','Microphone off.');}});
window.addEventListener('soulbot:pause-talk', () => {
  // Leaving the Talk page stops an actual microphone session, not idle warmup.
  if (capture || starting || active || playback) stopAll();
});
const unsubModelWarm=api?.onModelUpdate?.(item=>{
  if(!supportsCompanion||capture||starting||active||playback)return;
  if(item?.status==='installed'){cancelCompanion();if(workspaceTalk)prewarmTimer=setTimeout(()=>{prewarmTimer=null;void prepareCompanion();},150);}
  else if(item?.status==='downloading'&&companionPhase!=='cold'){
    cancelCompanion();show('idle','Preparing is paused while Packages download.');
  }
});
document.addEventListener?.('visibilitychange',()=>{if(document.hidden)cancelCompanion();else if(workspaceTalk&&!capture&&!starting)void prepareCompanion();});
window.addEventListener('pagehide', () => {
  stopMicTest();stopAll();
  if (typeof unsub === 'function') unsub();
  if (typeof unsubTrayStop === 'function') unsubTrayStop();
  if (typeof unsubChunks === 'function') unsubChunks();
  if (typeof unsubPhrases === 'function') unsubPhrases();
  if (typeof unsubSpeechEngine === 'function') unsubSpeechEngine();
  if (typeof unsubModelWarm === 'function') unsubModelWarm();
}, {once:true});
show(!api?.talk ? 'error' : 'idle', !api?.talk ? 'Desktop bridge unavailable. Open this panel through the Soulbot desktop host.' : 'Microphone off.');
void refreshDevices().catch(() => undefined);
if(supportsCompanion)void prepareCompanion();

