'use strict';
(() => {
  const api=window.soulbot;
  const byId=id=>document.getElementById(id);
  const ui=Object.fromEntries([
    'voice-studio-engine','voice-studio-packages','voice-studio-feedback','studio-create-form','studio-create-fields',
    'studio-voice-name','studio-reference-file','studio-reference-pick','studio-reference-summary','studio-reference-clear',
    'studio-reference-transcript','studio-voice-consent','studio-create-submit','studio-voice-list','studio-voices-empty',
    'studio-preview-form','studio-preview-name','studio-preview-text','studio-preview-play','studio-preview-stop','studio-preview-status',
    'studio-record-language','studio-record-prompt','studio-record-start','studio-record-stop','studio-record-timer','studio-record-status',
  ].map(id=>[id,byId(id)]));
  if(Object.values(ui).some(node=>!node))return;
  const maxBytes=1536*1024;
  let available=false,voices=[],selected=null,reference=null,busy=false,open=false,version=0,preview,previewEpoch=0;
  let recording,recordPending=false,recordEpoch=0;
  const prompts={en:'Every morning, I take a moment to notice the world around me. A little curiosity can turn an ordinary day into something unexpected. I like the sound of rain, the quiet of an evening, and discovering a new idea in a good conversation. There is always something worth learning.',it:'Ogni mattina mi prendo un momento per osservare il mondo intorno a me. Un po’ di curiosità può trasformare una giornata normale in qualcosa di inaspettato. Mi piace il rumore della pioggia, la tranquillità della sera e scoprire una nuova idea durante una bella conversazione. C’è sempre qualcosa da imparare.'};
  const isFn=name=>typeof api?.[name]==='function';
  const cleanError=error=>String(error?.message||error||'The voice operation failed.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0,420);
  function notice(text,error=false){ui['voice-studio-feedback'].textContent=text;ui['voice-studio-feedback'].dataset.error=String(error);}
  function status(text){ui['studio-preview-status'].textContent=text;}
  function stopPreview(){
    previewEpoch++;
    if(preview){preview.audio.pause();preview.audio.removeAttribute('src');preview.audio.load();URL.revokeObjectURL(preview.url);preview=undefined;}
    ui['studio-preview-stop'].disabled=true;
  }
  function clearReference(){
    reference=null;ui['studio-reference-file'].value='';ui['studio-reference-summary'].textContent='No file selected.';
    ui['studio-reference-clear'].hidden=true;ui['studio-voice-consent'].checked=false;
  }
  function removeDraft(){clearReference();ui['studio-voice-name'].value='';ui['studio-reference-transcript'].value='';}
  function paint(){
    ui['studio-create-fields'].disabled=!available||busy||!isFn('voiceStudioCreate');
    ui['studio-create-submit'].disabled=!available||busy||!!recording||recordPending||!reference||!ui['studio-voice-consent'].checked||!ui['studio-voice-name'].value.trim();
    ui['studio-record-start'].disabled=!available||busy||!!recording||recordPending||!ui['studio-voice-consent'].checked||!isFn('armVoiceStudioCapture')||!isFn('disarmVoiceStudioCapture')||!navigator.mediaDevices?.getUserMedia;
    ui['studio-record-stop'].disabled=!recording&&!recordPending;
    ui['studio-record-language'].disabled=!!recording||recordPending;
    ui['studio-reference-pick'].disabled=!!recording||recordPending||busy;
    ui['studio-reference-clear'].disabled=!!recording||recordPending||busy;
    ui['studio-voice-list'].replaceChildren();
    for(const voice of voices){
      const row=document.createElement('li');row.className='studio-saved-voice';
      const choose=document.createElement('button');choose.type='button';choose.className='studio-voice-select';
      choose.setAttribute('aria-pressed',String(selected===voice.id));choose.disabled=busy||!!recording||recordPending;
      const icon=document.createElement('span');icon.className='studio-voice-small-icon';icon.setAttribute('aria-hidden','true');icon.textContent='∿';
      const text=document.createElement('strong');text.textContent=voice.name;
      choose.append(icon,text);choose.addEventListener('click',()=>{stopPreview();selected=voice.id;status('');paint();});
      const remove=document.createElement('button');remove.type='button';remove.className='button button-secondary button-small';remove.textContent='Remove';
      remove.setAttribute('aria-label','Remove local voice '+voice.name);
      remove.disabled=busy||!!recording||recordPending||!isFn('voiceStudioRemove');
      remove.addEventListener('click',()=>{
        if(window.confirm('Permanently remove this local voice clone and its reference from this device?')!==true)return;
        void mutate(()=>api.voiceStudioRemove({id:voice.id}),'Voice clone removed.',false);
      });
      row.append(choose,remove);ui['studio-voice-list'].append(row);
    }
    ui['studio-voices-empty'].hidden=voices.length>0;
    const current=voices.find(item=>item.id===selected);
    ui['studio-preview-form'].hidden=!current;
    ui['studio-preview-name'].textContent=current?.name||'';
    ui['studio-preview-play'].disabled=!available||busy||!!recording||recordPending||!current||!isFn('voiceStudioPreview');
    ui['studio-preview-text'].disabled=busy;
    ui['studio-preview-stop'].disabled=!preview;
  }
  function apply(snapshot){
    if(!snapshot||typeof snapshot.available!=='boolean'||!Array.isArray(snapshot.voices))throw new Error('The desktop host returned invalid Voice Studio data.');
    available=snapshot.available;
    voices=snapshot.voices.filter(voice=>voice&&typeof voice.id==='string'&&/^clone-[a-f0-9]{32}$/.test(voice.id)&&typeof voice.name==='string');
    if(!voices.some(voice=>voice.id===selected)){stopPreview();selected=voices[0]?.id||null;}
    ui['voice-studio-engine'].textContent=String(snapshot.message||(available?'Local Base engine ready.':'Install the Qwen3-TTS Base voice cloning package to enable this studio.'));
    window.dispatchEvent(new CustomEvent('soulbot:voice-studio-updated',{detail:{available,voices:voices.map(({id,name})=>({id,name}))}}));
    paint();
  }
  async function refresh(){
    const generation=++version;
    if(!isFn('voiceStudioSnapshot')){
      available=false;ui['voice-studio-engine'].textContent='Voice Studio is unavailable in this desktop build.';paint();return;
    }
    busy=true;paint();notice('Checking local voice packages…');
    try{const snapshot=await api.voiceStudioSnapshot();if(generation===version&&open){apply(snapshot);notice('');}}
    catch(error){if(generation===version&&open){available=false;notice(cleanError(error),true);}}
    finally{if(generation===version){busy=false;paint();}}
  }
  async function mutate(run,success,created){
    if(busy)return;
    const generation=++version,known=new Set(voices.map(voice=>voice.id));
    stopPreview();busy=true;paint();notice(created?'Creating local voice…':'Removing local voice…');
    try{
      const result=await run();
      if(generation!==version||!open)return;
      apply(result);
      if(created){const added=voices.find(voice=>!known.has(voice.id));if(added)selected=added.id;removeDraft();}
      notice(success);
    }catch(error){if(generation===version&&open)notice(cleanError(error),true);}
    finally{if(generation===version){busy=false;paint();}}
  }
  // Inspect RIFF chunks without decoding, executing, or trusting a file extension.
  function inspectWave(bytes){
    if(bytes.byteLength<44||bytes.byteLength>maxBytes)throw new Error('Choose a WAV sample up to 30 seconds.');
    const view=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength);
    if(view.getUint32(0)!==0x52494646||view.getUint32(8)!==0x57415645||view.getUint32(4,true)!==bytes.byteLength-8)throw new Error('The file is not a complete WAV container.');
    let format,data=null,offset=12;
    while(offset+8<=view.byteLength){
      const tag=view.getUint32(offset),length=view.getUint32(offset+4,true),start=offset+8,end=start+length;
      if(end>view.byteLength)throw new Error('The WAV file is truncated.');
      if(tag===0x666d7420){
        if(format||length<16)throw new Error('Invalid WAV format.');
        const channels=view.getUint16(start+2,true),rate=view.getUint32(start+4,true),align=view.getUint16(start+12,true);
        if(view.getUint16(start,true)!==1||view.getUint16(start+14,true)!==16||![16000,24000].includes(rate)||channels!==1||align!==channels*2||view.getUint32(start+8,true)!==rate*align)throw new Error('Use mono 16-bit PCM WAV at 16 or 24 kHz.');
        format={rate,channels,align};
      }else if(tag===0x64617461){if(data!==null)throw new Error('Duplicate WAV data chunk.');data=length;}
      offset=end+(length%2);
    }
    if(offset!==view.byteLength||!format||!data||data%format.align)throw new Error('Invalid WAV audio data.');
    const duration=data/(format.rate*format.align);
    if(duration<3||duration>30)throw new Error('Choose between 3 and 30 seconds of reference speech.');
    return {...format,duration};
  }
  function recordStatus(message){ui['studio-record-status'].textContent=message;}
  function recordTimer(frames,rate){
    const sec=Math.min(30,Math.floor(frames/rate));
    ui['studio-record-timer'].textContent='00:'+String(sec).padStart(2,'0')+' / 00:30';
  }
  function promptText(){return prompts[ui['studio-record-language'].value]||prompts.en;}
  function updatePrompt(){ui['studio-record-prompt'].textContent=promptText();}
  function encodeRecording(parts,sampleRate){
    const frames=parts.reduce((total,part)=>total+part.length,0),mono=new Float32Array(frames);
    let offset=0;for(const part of parts){mono.set(part,offset);offset+=part.length;}
    const ratio=sampleRate/16000,count=Math.min(30*16000,Math.floor(frames/ratio));
    const buffer=new ArrayBuffer(44+count*2),view=new DataView(buffer);
    const tag=(index,text)=>[...text].forEach((ch,i)=>view.setUint8(index+i,ch.charCodeAt(0)));
    tag(0,'RIFF');view.setUint32(4,36+count*2,true);tag(8,'WAVE');tag(12,'fmt ');view.setUint32(16,16,true);
    view.setUint16(20,1,true);view.setUint16(22,1,true);view.setUint32(24,16000,true);view.setUint32(28,32000,true);
    view.setUint16(32,2,true);view.setUint16(34,16,true);tag(36,'data');view.setUint32(40,count*2,true);
    for(let i=0;i<count;i++){
      const at=i*ratio,a=Math.floor(at),end=Math.min(frames,at+ratio);
      let sample;
      if(ratio>1){let weighted=0;for(let j=a;j<end;j++)weighted+=mono[j]*(Math.min(j+1,end)-Math.max(j,at));sample=weighted/(end-at);}
      else sample=mono[a]+(mono[Math.min(frames-1,a+1)]-mono[a])*(at-a);
      sample=Math.max(-1,Math.min(1,sample));view.setInt16(44+i*2,Math.round(sample*(sample<0?32768:32767)),true);
    }
    return new Uint8Array(buffer);
  }
  function disposeRecording(session){
    if(!session)return;
    for(const track of session.stream?.getTracks()||[])track.stop();
    if(session.processor)session.processor.onaudioprocess=null;
    try{session.processor?.disconnect();session.source?.disconnect();session.silent?.disconnect();}catch{}
    if(session.context?.state!=='closed')void session.context?.close().catch(()=>undefined);
  }
  function releaseRecording(){
    if(isFn('disarmVoiceStudioCapture'))try{void Promise.resolve(api.disarmVoiceStudioCapture()).catch(()=>undefined);}catch{}
  }
  function endRecording(keep){
    const session=recording,wasPending=recordPending;
    ++recordEpoch;recording=undefined;recordPending=false;
    if(session||wasPending)releaseRecording();
    disposeRecording(session);
    if(keep&&session&&open){
      try{
        const bytes=encodeRecording(session.parts,session.context.sampleRate),info=inspectWave(bytes);
        reference=bytes;
        ui['studio-reference-summary'].textContent='Recorded reference · '+info.duration.toFixed(1)+' s · 16 kHz';
        ui['studio-reference-clear'].hidden=false;
        ui['studio-reference-transcript'].value=session.prompt;
        recordTimer(session.frames,session.context.sampleRate);
        recordStatus('Sample ready. Correct the spoken transcript if any words differed from the prompt.');
        notice('');
      }catch(error){recordStatus('Microphone off.');notice(cleanError(error),true);}
    }else{recordTimer(0,1);recordStatus('Microphone off.');}
    paint();
  }
  async function startRecording(){
    if(!open||!available||busy||recording||recordPending||!ui['studio-voice-consent'].checked||!isFn('armVoiceStudioCapture')||!isFn('disarmVoiceStudioCapture'))return;
    const Context=window.AudioContext||window.webkitAudioContext;
    if(!Context||!navigator.mediaDevices?.getUserMedia){notice('Audio recording is unavailable in this workspace.',true);return;}
    const epoch=++recordEpoch;recordPending=true;stopPreview();recordStatus('Requesting microphone access…');recordTimer(0,1);paint();
    let context,stream,session;
    try{
      await api.armVoiceStudioCapture();
      if(epoch!==recordEpoch||!open){if(!recordPending&&!recording)releaseRecording();return;}
      context=new Context();
      const resumed=context.resume();void resumed.catch(()=>undefined);
      stream=await navigator.mediaDevices.getUserMedia({audio:{channelCount:1,echoCancellation:false,noiseSuppression:false,autoGainControl:false},video:false});
      if(epoch!==recordEpoch||!open){disposeRecording({context,stream});if(!recordPending&&!recording)releaseRecording();return;}
      await resumed;
      if(epoch!==recordEpoch||!open){disposeRecording({context,stream});if(!recordPending&&!recording)releaseRecording();return;}
      const source=context.createMediaStreamSource(stream),processor=context.createScriptProcessor(2048,1,1),silent=context.createGain();
      silent.gain.value=0;
      session={context,stream,source,processor,silent,frames:0,parts:[],prompt:promptText()};
      recording=session;recordPending=false;
      // Clear a prior file only once the new capture is ready; keep the
      // explicit consent checked for the just-authorized recording.
      reference=null;ui['studio-reference-file'].value='';ui['studio-reference-summary'].textContent='Recording local reference…';ui['studio-reference-clear'].hidden=true;
      processor.onaudioprocess=event=>{
        if(recording!==session)return;
        const frame=event.inputBuffer.getChannelData(0),remaining=Math.floor(context.sampleRate*30)-session.frames;
        if(remaining>0){
          const part=new Float32Array(frame.subarray(0,remaining));session.parts.push(part);session.frames+=part.length;
          recordTimer(session.frames,context.sampleRate);
        }
        if(session.frames>=Math.floor(context.sampleRate*30))endRecording(true);
      };
      source.connect(processor);processor.connect(silent);silent.connect(context.destination);
      for(const track of stream.getAudioTracks())track.addEventListener('ended',()=>{if(recording===session){endRecording(false);notice('The microphone disconnected. Record again to create a reference.',true);}},{once:true});
      recordStatus('Recording locally. Read the prompt aloud.');notice('');paint();
    }catch(error){
      disposeRecording(session||{context,stream});
      if(epoch===recordEpoch){recording=undefined;recordPending=false;releaseRecording();recordStatus('Microphone off.');notice(cleanError(error),true);paint();}
    }
  }
  updatePrompt();
  ui['studio-record-language'].addEventListener('change',updatePrompt);
  ui['studio-record-start'].addEventListener('click',()=>void startRecording());
  ui['studio-record-stop'].addEventListener('click',()=>endRecording(!!recording));
  ui['voice-studio-packages'].addEventListener('click',()=>window.dispatchEvent(new Event('soulbot:open-packages')));
  ui['studio-reference-pick'].addEventListener('click',()=>{ui['studio-reference-file'].value='';ui['studio-reference-file'].click();});
  ui['studio-reference-clear'].addEventListener('click',()=>{clearReference();paint();});
  ui['studio-reference-file'].addEventListener('change',async()=>{
    const file=ui['studio-reference-file'].files?.[0],generation=version;
    clearReference();
    if(!file||busy||!open)return;
    if(!/\.wav$/i.test(file.name)||!file.size||file.size>maxBytes){notice('Choose a WAV sample up to 30 seconds.',true);paint();return;}
    try{
      const bytes=new Uint8Array(await file.arrayBuffer()),info=inspectWave(bytes);
      if(generation!==version||!open)return;
      reference=bytes;
      ui['studio-reference-summary'].textContent=file.name+' · '+info.duration.toFixed(1)+' s · '+info.rate/1000+' kHz';
      ui['studio-reference-clear'].hidden=false;notice('');
    }catch(error){if(generation===version&&open)notice(cleanError(error),true);}
    finally{if(generation===version)paint();}
  });
  ui['studio-voice-name'].addEventListener('input',paint);
  ui['studio-voice-consent'].addEventListener('input',()=>{if(!ui['studio-voice-consent'].checked&&(recording||recordPending))endRecording(false);paint();});
  ui['studio-create-form'].addEventListener('submit',event=>{
    event.preventDefault();
    const name=ui['studio-voice-name'].value.trim(),transcript=ui['studio-reference-transcript'].value.trim();
    if(!available||busy||recording||recordPending||!isFn('voiceStudioCreate')||!reference||!ui['studio-voice-consent'].checked||!name||name.length>80||transcript.length>4000){notice('Choose a valid reference, name, and confirm voice permission.',true);return;}
    void mutate(()=>api.voiceStudioCreate({name,wav:reference,transcript,consent:true}),'Voice created and saved locally.',true);
  });
  ui['studio-preview-form'].addEventListener('submit',async event=>{
    event.preventDefault();
    const id=selected,text=ui['studio-preview-text'].value.trim();
    if(!available||busy||recording||recordPending||!id||!text||text.length>300||!isFn('voiceStudioPreview'))return;
    stopPreview();const epoch=previewEpoch,generation=++version;
    busy=true;paint();status('Generating synthetic speech…');
    try{
      const result=await api.voiceStudioPreview({id,text});
      if(!open||generation!==version||epoch!==previewEpoch||selected!==id)return;
      const bytes=result?.wav;
      const wav=bytes instanceof Uint8Array?bytes:Array.isArray(bytes)?Uint8Array.from(bytes):null;
      if(!wav||!wav.byteLength||wav.byteLength>32*1024*1024)throw new Error('The voice engine returned invalid playback audio.');
      const url=URL.createObjectURL(new Blob([wav],{type:'audio/wav'})),audio=new Audio(url);
      preview={audio,url};ui['studio-preview-stop'].disabled=false;
      audio.addEventListener('ended',()=>{if(preview?.audio===audio){stopPreview();status('Preview finished.');}},{once:true});
      audio.addEventListener('error',()=>{if(preview?.audio===audio){stopPreview();status('Could not play preview.');}},{once:true});
      await audio.play();if(preview?.audio===audio)status('Playing the local voice preview.');
    }catch(error){if(generation===version&&open)status(cleanError(error));}
    finally{if(generation===version){busy=false;paint();}}
  });
  ui['studio-preview-stop'].addEventListener('click',()=>{stopPreview();status('Preview stopped.');});
  function screenChanged(event){
    const next=event.detail?.screen==='voices';
    if(next===open)return;open=next;
    if(open){void refresh();}
    else{version++;busy=false;endRecording(false);stopPreview();removeDraft();notice('');}
  }
  window.addEventListener('soulbot:workspace-page',screenChanged);
  window.addEventListener('pagehide',()=>{version++;endRecording(false);stopPreview();removeDraft();});
  paint();
})();
