'use strict';

const $ = id => document.getElementById(id);
const ui = Object.fromEntries([
  'microphone','output','device-note','talk','stop','clear','status-pill','status-label',
  'status-message','transcript-empty','transcript-list',
].map(id => [id, $(id)]));
const api = window.soulbot;
const media = navigator.mediaDevices;
const rate = 16000, maxSeconds = 30;
const preRollSeconds = 0.24, minSpeechSeconds = 0.16, tailSeconds = 0.18;
// Short, confidently voiced turns finish quickly; a longer or hesitating
// speaker gets extra silence. A pause is not itself an interruption.
function endSilenceSeconds(segment) {
  return Math.min(.90, .52 + Math.min(.22, segment.voiced * .055) + Math.min(.16, segment.pauseBudget));
}
function monotonicNow() { return performance.now(); }
function feedbackLatency(turn, session) {
  const elapsed = Math.max(0, monotonicNow() - turn.speechEndedAt);
  session.lastLatencyMs = Math.round(elapsed);
  ui['status-message'].textContent = `Speaking · First audio ${(elapsed / 1000).toFixed(2)} s after speech.`;
}
const stages = {
  idle: 'Idle', warming: 'Starting', listening: 'Listening', recording: 'Recording',
  transcribing: 'Transcribing', thinking: 'Thinking', synthesizing: 'Synthesizing',
  speaking: 'Speaking', error: 'Error',
};

let capture, active, playback, generation = 0, starting = false, outputRevision = 0;

function show(stage, message) {
  ui['status-pill'].dataset.stage = stage;
  ui['status-label'].textContent = stages[stage] || stage;
  ui['status-message'].textContent = message;
  ui.talk.disabled = !api?.talk || !media?.getUserMedia || starting || !!capture;
  ui.stop.disabled = !starting && !capture && !active && !playback;
  ui.talk.textContent = capture ? 'Mic active' : 'Talk';
}

function getSelection(key) {
  try { return localStorage.getItem('soulbot:' + key) || 'default'; } catch { return 'default'; }
}

function saveSelection(key, value) {
  try { localStorage.setItem('soulbot:' + key, value); } catch { /* selection still works this session */ }
}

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

function append(role, value) {
  if (typeof value !== 'string' || !value.trim()) return;
  const row = document.createElement('li');
  row.dataset.role = role;
  const speaker = document.createElement('span');
  speaker.className = 'role';
  speaker.textContent = role === 'user' ? 'You' : 'Soulbot';
  const text = document.createElement('span');
  text.textContent = value.trim().slice(0, 8000);
  row.append(speaker, text);
  ui['transcript-list'].append(row);
  while (ui['transcript-list'].childElementCount > 40) ui['transcript-list'].firstElementChild.remove();
  ui['transcript-empty'].hidden = true;
  ui.clear.disabled = false;
  const surface = ui['transcript-list'].parentElement;
  surface.scrollTop = surface.scrollHeight;
}

function stopAudio() {
  outputRevision += 1;
  if (!playback) return;
  const { audio, uri } = playback;
  playback = undefined;
  audio.pause();
  audio.removeAttribute('src');
  audio.load();
  URL.revokeObjectURL(uri);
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
  const requestId = active?.id ?? playback?.requestId ?? (endSession ? session?.lastRequestId : undefined);
  active = undefined;
  if (endSession) {
    // capture_end releases the native session; keep an immediate cancellation for
    // pending generation/output. A closed session is never used for new prompts.
    if(requestId) {
      try { void Promise.resolve(api?.stop?.({requestId,interrupt:false})).catch(()=>undefined); }
      catch { /* already stopped locally */ }
    }
  } else {
    settleNativeTurn(session,'stop',requestId,{interrupt:true});
  }
  stopAudio();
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

function stopAll() {
  generation += 1;
  starting = false;
  const prior = capture;
  capture = undefined;
  stopTurn(true, prior);
  dispose(prior);
  void api?.disarmCapture?.().catch(() => undefined);
  clearTranscript();
  show('idle', 'Microphone off.');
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

async function playWave(wav, session, requestId, turn, onComplete) {
  if (session !== capture || (!ArrayBuffer.isView(wav) && !(wav instanceof ArrayBuffer)) || !wav.byteLength) return false;
  const uri = URL.createObjectURL(new Blob([wav], {type:'audio/wav'}));
  const audio = new Audio(uri);
  const version = ++outputRevision;
  playback = { audio, uri, version, requestId };
  function complete(stage, message) {
    if (playback?.version !== version || session !== capture) return;
    stopAudio();
    if(onComplete){onComplete(stage,message);return;}
    settleNativeTurn(session,stage==='listening'?'outputFinished':'stop',requestId);
    if (session === capture && !session.segment && !active) show(stage, message);
  }
  // 'playing' is emitted only when the media actually starts, unlike the
  // returned play() promise or the completion of synthesis.
  audio.addEventListener('playing', () => {
    if (session === capture && playback?.version === version && !turn.firstPlaying) {turn.firstPlaying=true; feedbackLatency(turn, session);}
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

function pumpStream(turn) {
  const {session,id}=turn;
  if(active!==turn || session!==capture || playback) return;
  const wave=turn.chunks.get(turn.nextSequence);
  if(wave) {
    turn.chunks.delete(turn.nextSequence);
    void playWave(wave,session,id,turn,(stage,message)=>{
      if(active!==turn || session!==capture)return;
      if(stage==='error'){
        active=undefined; settleNativeTurn(session,'stop',id); show(stage,message); return;
      }
      turn.nextSequence++;
      pumpStream(turn);
      if(!playback && active===turn)show('thinking','Preparing the next part of the reply.');
    }).then(ok=>{
      if(!ok && active===turn && session===capture && !playback) {
        active=undefined; settleNativeTurn(session,'stop',id); show('error','A reply audio chunk was invalid.');
      }
    });
    return;
  }
  if(turn.expectedChunks!==null && turn.nextSequence===turn.expectedChunks){
    active=undefined;
    settleNativeTurn(session,'outputFinished',id);
    show('listening','Listening for your next turn.');
  }
}
async function submit(session, segment) {
  if (session !== capture) return;
  if (segment.voiced < minSpeechSeconds) { show('listening','Microphone active. Speak when ready.'); return; }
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
  const turn = {id, session, captionShown:false, speechEndedAt: segment.lastVoicedAt, chunks:new Map(), nextSequence:0, expectedChunks:null, firstPlaying:false, phase:"transcribing", resumeSegment:segment};
  session.lastLatencyMs = undefined;
  session.lastRequestId = id;
  active = turn;
  show('transcribing','Sending this utterance to the local voice pipeline.');
  try {
    if(session.turnSettlement) await session.turnSettlement;
    if (active !== turn || session !== capture) return;
    const reply = await api.talk({ wav, requestId:id });
    if (active !== turn || session !== capture) return;
    if(!turn.captionShown)append('user', reply?.transcript);
    append('soulbot', reply?.reply);
    if(Number.isSafeInteger(reply?.chunks) && reply.chunks>0) {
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
      active = undefined;
      stopAudio();
      settleNativeTurn(session,'stop',id);
      show('error', errorMessage(error));
    }
  }
}

function captureFrame(session, input) {
  if (session !== capture) return;
  const dt = input.length / session.context.sampleRate;
  let square = 0;
  for (const value of input) square += value * value;
  const rms = Math.sqrt(square / input.length);
  // Hysteresis keeps quieter syllables within an existing turn. Echo
  // cancellation is handled by the input stream; raise only the onset
  // threshold while the bot is audibly speaking.
  const threshold = Math.max(.0075, Math.min(.06, session.floor * (session.segment ? 2.0 : 3.1))) * (!session.segment && playback ? 1.7 : 1);
  const voiced = rms >= threshold;
  if (!voiced && !session.segment && !playback) session.floor = session.floor * Math.exp(-dt * 2) + rms * (1 - Math.exp(-dt * 2));
  const part = new Float32Array(input);
  if (!session.segment) {
    session.preroll.push({ part, dt });
    session.prerollTime += dt;
    while (session.prerollTime > preRollSeconds + dt && session.preroll.length > 1) {
      session.prerollTime -= session.preroll.shift().dt;
    }
    session.onset = voiced ? session.onset + dt : Math.max(0, session.onset - dt*2);
    if (voiced) session.lastVoicedAt = monotonicNow();
    if (session.onset < (playback ? .135 : .070)) return;
    // If the speaker resumes just after endpoint detection but before ASR
    // completes, this was likely a hesitation rather than a new request.
    // Cancel the provisional turn and re-submit both speech parts together.
    const previous=active;
    const resume=previous?.phase==='transcribing' && !previous.captionShown && !playback
      && previous.resumeSegment && session.lastVoicedAt-previous.speechEndedAt<1300
      && previous.resumeSegment.length+session.prerollTime<maxSeconds-1
      ? previous.resumeSegment : undefined;
    stopTurn();
    session.segment = {
      parts:[...(resume?.parts||[]),...session.preroll.map(frame => frame.part)],
      length:(resume?.length||0)+session.prerollTime, voiced:(resume?.voiced||0)+session.onset,
      silence:0, pauseBudget:(resume?.pauseBudget||0)+(resume?.silence||0), trailingFrames:[], lastVoicedAt:session.lastVoicedAt,
    };
    session.preroll=[]; session.prerollTime=0; session.onset=0;
    show('recording','Recording this utterance.');
    return;
  }
  const segment = session.segment;
  segment.parts.push(part);
  segment.length += dt;
  if (voiced) {
    if (segment.silence > .12) segment.pauseBudget += segment.silence * .35;
    segment.voiced += dt;
    segment.silence = 0;
    segment.trailingFrames = [];
    segment.lastVoicedAt = monotonicNow();
  } else {
    segment.silence += dt;
    segment.trailingFrames.push(dt);
  }
  if (segment.length >= maxSeconds || segment.silence >= endSilenceSeconds(segment)) {
    session.segment = undefined;
    void submit(session, segment);
  }
}

async function start() {
  if (!api?.talk || !media?.getUserMedia || starting || capture) return;
  const contextType = window.AudioContext || window.webkitAudioContext;
  if (!contextType) { show('error','Audio capture is not available in this browser.'); return; }
  const token = ++generation;
  starting = true;
  show('warming','Requesting microphone access.');
  let context, stream, session;
  try {
    context = new contextType();
    const resumed = context.resume();
    void resumed.catch(() => undefined);
    const audio = { echoCancellation:true, noiseSuppression:true, autoGainControl:false, channelCount:1 };
    const mic = ui.microphone.value !== 'default' ? ui.microphone.value : getSelection('microphone');
    if (mic !== 'default') audio.deviceId = { exact:mic };
    await api.armCapture?.();
    if (token !== generation) { void context.close().catch(() => undefined); return; }
    stream = await media.getUserMedia({ audio, video:false });
    if (token !== generation) { dispose({context,stream}); return; }
    await resumed;
    if (token !== generation) { dispose({context,stream}); return; }
    // Chromium's time-domain callback keeps this pilot self-contained; a future AudioWorklet can take over capture.
    const source = context.createMediaStreamSource(stream), processor = context.createScriptProcessor(512,1,1);
    const mute = context.createGain();
    mute.gain.value = 0;
    session = { context, stream, source, processor, mute, floor:.003, preroll:[], prerollTime:0, onset:0 };
    capture = session;
    processor.onaudioprocess = event => captureFrame(session,event.inputBuffer.getChannelData(0));
    source.connect(processor);
    processor.connect(mute);
    mute.connect(context.destination);
    for (const track of stream.getAudioTracks()) track.addEventListener('ended', () => {
      if (capture === session) { stopAll(); show('error','The microphone disconnected. Select a device and choose Talk.'); }
    }, {once:true});
    starting = false;
    show('listening','Microphone active. Speak when ready.');
    void refreshDevices().catch(() => undefined);
  } catch (error) {
    if (stream && context) dispose(session || {context,stream});
    else if (context?.state !== 'closed') void context?.close().catch(() => undefined);
    if (token !== generation) return;
    void api?.disarmCapture?.().catch(() => undefined);
    capture = undefined;
    starting = false;
    if (error?.name === 'OverconstrainedError' || error?.name === 'NotFoundError') {
      ui.microphone.value = 'default';
      saveSelection('microphone','default');
    }
    show('error', errorMessage(error));
  }
}

ui.talk.addEventListener('click', () => void start());
ui.stop.addEventListener('pointerdown', event => { if (event.button === 0) stopAll(); });
ui.stop.addEventListener('click', () => stopAll());
function clearTranscript(){
  ui['transcript-list'].replaceChildren();
  ui['transcript-empty'].hidden = false;
  ui.clear.disabled = true;
}
ui.clear.addEventListener('click',clearTranscript);
ui.microphone.addEventListener('change', () => {
  saveSelection('microphone',ui.microphone.value);
  if (capture || starting) { stopAll(); void start(); }
});
ui.output.addEventListener('change', () => {
  saveSelection('output',ui.output.value);
  if (playback?.audio.setSinkId) {
    void playback.audio.setSinkId(ui.output.value).catch(error => {
      if (capture) show('error', errorMessage(error));
    });
  }
});
media?.addEventListener?.('devicechange', () => { void refreshDevices().catch(() => undefined); });
const unsub = api?.onStatus?.(event => {
  if (!active || active.id !== event?.requestId || !Object.hasOwn(stages,event.stage)) return;
  active.phase=event.stage;
  if(event.stage==='thinking'&&typeof event.message==='string'&&!active.captionShown){
    append('user',event.message);
    active.captionShown=true;
  }
  if(!playback)show(event.stage, stages[event.stage]);
});
const unsubChunks=api?.onAudioChunk?.(event=>{
  const turn=active;
  if(!turn || event.requestId!==turn.id || !Number.isSafeInteger(event.sequence) || event.sequence<turn.nextSequence || event.sequence>256 || !event.wav?.byteLength)return;
  if(!turn.chunks.has(event.sequence))turn.chunks.set(event.sequence,event.wav);
  pumpStream(turn);
});
const unsubTrayStop = api?.onStopListening?.(() => stopAll());
window.addEventListener('soulbot:pause-talk', () => {
  if (capture || starting || active || playback) stopAll();
});
window.addEventListener('pagehide', () => {
  stopAll();
  if (typeof unsub === 'function') unsub();
  if (typeof unsubTrayStop === 'function') unsubTrayStop();
  if (typeof unsubChunks === 'function') unsubChunks();
}, {once:true});
show(!api?.talk ? 'error' : 'idle', !api?.talk ? 'Desktop bridge unavailable. Open this panel through the Soulbot desktop host.' : 'Microphone off.');
void refreshDevices().catch(() => undefined);

