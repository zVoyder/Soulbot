'use strict';

const $ = id => document.getElementById(id);
const ui = Object.fromEntries([
  'microphone','output','device-note','talk','stop','clear','status-pill','status-label',
  'status-message','transcript-empty','transcript-list',
].map(id => [id, $(id)]));
const api = window.soulbot;
const media = navigator.mediaDevices;
const rate = 16000, maxSeconds = 12;
const preRollSeconds = 0.20, endSilenceSeconds = 0.64, minSpeechSeconds = 0.2;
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

async function playWave(wav, session, requestId) {
  if (session !== capture || (!ArrayBuffer.isView(wav) && !(wav instanceof ArrayBuffer)) || !wav.byteLength) return false;
  const uri = URL.createObjectURL(new Blob([wav], {type:'audio/wav'}));
  const audio = new Audio(uri);
  const version = ++outputRevision;
  playback = { audio, uri, version, requestId };
  function complete(stage, message) {
    if (playback?.version !== version || session !== capture) return;
    settleNativeTurn(session,stage==='listening'?'outputFinished':'stop',requestId);
    stopAudio();
    if (session === capture && !session.segment && !active) show(stage, message);
  }
  audio.addEventListener('ended', () => complete('listening','Listening for your next turn.'), {once:true});
  audio.addEventListener('error', () => complete('error','The reply audio could not play. Your microphone is still active.'), {once:true});
  try {
    if (typeof audio.setSinkId === 'function' && ui.output.value !== 'default') await audio.setSinkId(ui.output.value);
    if (session !== capture || playback?.version !== version) return false;
    await audio.play();
    if (session !== capture || playback?.version !== version) return false;
    show('speaking','Playing the reply. Speak to interrupt, or choose Stop.');
    return true;
  } catch (error) {
    complete('error', errorMessage(error));
    return true;
  }
}

async function submit(session, segment) {
  if (session !== capture) return;
  if (segment.voiced < minSpeechSeconds) { show('listening','Microphone active. Speak when ready.'); return; }
  const wav = wavFromChunks(segment.parts, session.context.sampleRate);
  const id = crypto.randomUUID();
  const turn = {id, session, captionShown:false};
  session.lastRequestId = id;
  active = turn;
  show('transcribing','Sending this utterance to the local voice pipeline.');
  try {
    if(session.turnSettlement) await session.turnSettlement;
    if (active !== turn || session !== capture) return;
    const reply = await api.talk({ wav, requestId:id });
    if (active !== turn || session !== capture) return;
    active = undefined;
    if(!turn.captionShown)append('user', reply?.transcript);
    append('soulbot', reply?.reply);
    if (!await playWave(reply?.wav, session, id) && session === capture && !session.segment && !active && !playback) {
      if(reply?.reply) settleNativeTurn(session,'stop',id);
      show('listening', reply?.transcript ? 'Listening for your next turn.' : 'No speech recognized. Listening again.');
    }
  } catch (error) {
    if (active === turn && session === capture) {
      active = undefined;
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
  const threshold = Math.max(0.012, Math.min(0.06, session.floor * 3.2)) * (playback ? 1.55 : 1);
  const voiced = rms >= threshold;
  if (!voiced && !session.segment && !playback) session.floor = session.floor * .95 + rms * .05;
  const part = new Float32Array(input);
  if (!session.segment) {
    session.preroll.push({ part, dt });
    session.prerollTime += dt;
    while (session.prerollTime > preRollSeconds + dt && session.preroll.length > 1) {
      session.prerollTime -= session.preroll.shift().dt;
    }
    session.onset = voiced ? session.onset + dt : 0;
    if (session.onset < (playback ? .135 : .070)) return;
    stopTurn();
    session.segment = {
      parts:session.preroll.map(frame => frame.part), length:session.prerollTime, voiced:session.onset, silence:0,
    };
    session.preroll=[]; session.prerollTime=0; session.onset=0;
    show('recording','Recording this utterance.');
    return;
  }
  const segment = session.segment;
  segment.parts.push(part);
  segment.length += dt;
  if (voiced) { segment.voiced += dt; segment.silence = 0; } else segment.silence += dt;
  if (segment.length >= maxSeconds || segment.silence >= endSilenceSeconds) {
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
    const source = context.createMediaStreamSource(stream), processor = context.createScriptProcessor(2048,1,1);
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
  if(event.stage==='thinking'&&typeof event.message==='string'&&!active.captionShown){
    append('user',event.message);
    active.captionShown=true;
  }
  show(event.stage, stages[event.stage]);
});
const unsubTrayStop = api?.onStopListening?.(() => stopAll());
window.addEventListener('soulbot:pause-talk', () => {
  if (capture || starting || active || playback) stopAll();
});
window.addEventListener('pagehide', () => {
  stopAll();
  if (typeof unsub === 'function') unsub();
  if (typeof unsubTrayStop === 'function') unsubTrayStop();
}, {once:true});
show(!api?.talk ? 'error' : 'idle', !api?.talk ? 'Desktop bridge unavailable. Open this panel through the Soulbot desktop host.' : 'Microphone off.');
void refreshDevices().catch(() => undefined);

