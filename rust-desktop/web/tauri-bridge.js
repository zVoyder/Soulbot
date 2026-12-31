'use strict';
(() => {
  const app = window.__TAURI__;
  if (!app?.core?.invoke || !app.event?.listen) return;
  let captureId = 0, version = 0, pendingNonce = null;
  let studioId=0,studioVersion=0,studioNonce=null;
  let micTestId=0,micTestVersion=0,micTestNonce=null;
  function listen(name, callback) {
    let disposed = false, detach;
    void app.event.listen(name, ({payload}) => { if (!disposed) callback(payload); })
      .then(release => { if (disposed) release(); else detach = release; }).catch(() => undefined);
    return () => { disposed = true; if (detach) detach(); };
  }
  window.soulbot = Object.freeze({
    localIdentity(){return app.core.invoke("local_identity");},
    companionPrepare({nonce,speechLanguage=null}) {
      return app.core.invoke('companion_prepare',typeof speechLanguage==='string'&&/^[a-z]{2,3}$/.test(speechLanguage)?{nonce,speechLanguage}:{nonce});
    },
    companionCancel({nonce}) { return app.core.invoke('companion_cancel',{nonce}); },
    async armCapture(speechLanguage=null,noiseFilter=false) {
      const current = ++version;
      const nonce = 'capture-' + current;
      pendingNonce = nonce;
      let id,result;
      try { const payload=typeof speechLanguage==='string'&&/^[a-z]{2,3}$/.test(speechLanguage)?{nonce,speechLanguage}:{nonce};if(noiseFilter===true)payload.noiseFilter=true;result=await app.core.invoke('capture_begin',payload);id=typeof result==='number'?result:result?.captureId; }
      finally { if (pendingNonce === nonce) pendingNonce=null; }
      if (current !== version) {
        await app.core.invoke('capture_end',{captureId:id});
        throw new Error('Talk was stopped.');
      }
      captureId = id;return {denoiseReady:result?.denoiseReady===true};
    },
    async denoiseCapture(samples,reset=false){
      if(!captureId)throw new Error("Talk is not active.");
      if(!Array.isArray(samples)||samples.length>1920||(!reset&&(!samples.length||samples.length%480!==0))||(reset&&samples.length))throw new Error("Invalid denoiser frame.");
      return app.core.invoke("denoise_capture",{captureId,samples,reset});
    },
    async disarmCapture({requestId,playedThrough,completed}={}) {
      version += 1;
      const id = captureId;
      captureId = 0;
      const nonce=pendingNonce;
      pendingNonce=null;
      if (nonce) await app.core.invoke('capture_cancel_pending',{nonce});
      if (id) {
        if(requestId){try{if(completed)await app.core.invoke('talk_output_finished',{captureId:id,requestId});else await app.core.invoke('talk_interrupt',{captureId:id,requestId,...(Number.isSafeInteger(playedThrough)&&playedThrough>0?{playedThrough}:{})});}catch{/* Still release this exact capture. */}}
        await app.core.invoke('capture_end',{captureId:id});
      }
    },
    async companionGreet({requestId}) {
      if(!captureId)throw new Error('Start Talk in the workspace first.');
      const result=await app.core.invoke('companion_greet',{captureId,requestId});
      return {...result,wav:Array.isArray(result.wav)?Uint8Array.from(result.wav):undefined};
    },
    async talk({wav,requestId}) {
      if (!captureId) throw new Error('Start Talk in the workspace first.');
      if (!(wav instanceof ArrayBuffer) || wav.byteLength > 44 + 30 * 16000 * 2) throw new Error('Invalid Talk audio.');
      const result = await app.core.invoke('talk',{captureId,requestId,wav:Array.from(new Uint8Array(wav))});
      return {...result, wav:Array.isArray(result.wav)?Uint8Array.from(result.wav):undefined};
    },
    async armMicTest(){
      const current=++micTestVersion,nonce='mic-test-'+current;micTestNonce=nonce;
      let id;
      try{id=await app.core.invoke('mic_test_begin',{nonce});}
      finally{if(micTestNonce===nonce)micTestNonce=null;}
      if(current!==micTestVersion){await app.core.invoke('mic_test_end',{captureId:id});throw new Error('Microphone test cancelled.');}
      micTestId=id;
    },
    async disarmMicTest(){
      micTestVersion++;
      const id=micTestId,nonce=micTestNonce;micTestId=0;micTestNonce=null;
      if(id||nonce)await app.core.invoke('mic_test_end',{captureId:id||null,nonce});
    },
    async armVoiceStudioCapture(){
      const current=++studioVersion,nonce='studio-'+current;studioNonce=nonce;
      let id;
      try{id=await app.core.invoke('voice_studio_capture_begin',{nonce});}
      finally{if(studioNonce===nonce)studioNonce=null;}
      if(current!==studioVersion){await app.core.invoke('voice_studio_capture_end',{captureId:id});throw new Error('Voice recording cancelled.');}
      studioId=id;
    },
    async disarmVoiceStudioCapture(){
      studioVersion++;
      const id=studioId,nonce=studioNonce;studioId=0;studioNonce=null;
      if(id||nonce)await app.core.invoke('voice_studio_capture_end',{captureId:id||null,nonce});
    },
    voiceStudioSnapshot(){return app.core.invoke('voice_studio_snapshot');},
    voiceStudioCreate({name,wav,transcript,consent}){
      if(!(wav instanceof Uint8Array)||wav.byteLength>1500000||consent!==true)throw new Error('Invalid or unapproved voice reference.');
      return app.core.invoke('voice_studio_create',{name,wav:Array.from(wav),transcript,consent});
    },
    async voiceStudioPreview({id,text}){
      const result=await app.core.invoke('voice_studio_preview',{id,text});
      return {...result,wav:Array.isArray(result.wav)?Uint8Array.from(result.wav):undefined};
    },
    voiceStudioRemove({id}){return app.core.invoke('voice_studio_remove',{id});},
    async prepareAsr({requestId,wav}){
      if(!captureId)throw new Error('Talk is not active.');
      const data=wav instanceof Uint8Array?wav:wav instanceof ArrayBuffer?new Uint8Array(wav):null;
      if(!data||data.byteLength>44+30*16000*2)throw new Error('Invalid speech preparation audio.');
      return app.core.invoke('asr_prepare',{captureId,requestId,wav:Array.from(data)});
    },
    async probeInterruption({requestId,wav}){
      if(!captureId)throw new Error('Talk is not active.');
      const data=wav instanceof Uint8Array?wav:wav instanceof ArrayBuffer?new Uint8Array(wav):null;
      if(!data||data.byteLength>44+30*16000*2)throw new Error('Invalid overlapping speech audio.');
      return app.core.invoke('asr_prepare',{captureId,requestId,wav:Array.from(data),verifyInterruption:true});
    },
    async captionPreview({requestId,wav}) {
      if(!captureId) throw new Error('Talk is not active.');
      const data=wav instanceof Uint8Array?wav:wav instanceof ArrayBuffer?new Uint8Array(wav):null;
      if(!data||data.byteLength>44+8*16000*2)throw new Error('Invalid interim caption audio.');
      return app.core.invoke('caption_preview',{captureId,requestId,wav:Array.from(data)});
    },
    async cancelCaptionPreview(){if(captureId)await app.core.invoke('caption_cancel_preview',{captureId});},
    async stop({requestId,playedThrough}) { if(captureId) await app.core.invoke('talk_interrupt',{captureId,requestId,...(Number.isSafeInteger(playedThrough)&&playedThrough>0?{playedThrough}: {})}); },
    async outputFinished({requestId}) { if(captureId) await app.core.invoke('talk_output_finished',{captureId,requestId}); },
    onStatus(callback) { return listen('soulbot:status',callback); },
    onReplyPhrase(callback) { return listen('soulbot:reply-phrase',callback); },
    onSpeechEngine(callback) { return listen('soulbot:speech-engine',callback); },
    onVoiceEngine(callback) { return listen('soulbot:voice-engine',callback); },
    onAudioChunk(callback) { return listen('soulbot:audio-chunk',event=>callback({...event,wav:Array.isArray(event.wav)?Uint8Array.from(event.wav):undefined})); },
    onStopListening(callback) { return listen('soulbot:stop-listening',callback); },
    discordStatus() { return app.core.invoke('discord_status'); },
    discordInvite() { return app.core.invoke('discord_invite'); },
    discordStart() { return app.core.invoke('discord_start'); },
    discordStop() { return app.core.invoke('discord_stop'); },
    discordConfigure() { return app.core.invoke('discord_configure'); },
    discordPortal() { return app.core.invoke('discord_open_portal'); },
    onDiscordCaption(callback) { return listen('soulbot:discord-caption', callback); },
    onDiscordTurnState(callback) { return listen('soulbot:discord-turn-state', callback); },
    characters() { return app.core.invoke('characters'); },
    saveCharacter(draft) { return app.core.invoke('save_character',{draft}); },
    deleteCharacter({id}) { return app.core.invoke('delete_character',{id}); },
    activateCharacter({id}) { return app.core.invoke('activate_character',{id}); },
    pickAvatar({id,bytes}) {
      const data = bytes instanceof Uint8Array ? bytes : null;
      if (!data || !data.byteLength || data.byteLength>3*1024*1024) throw new Error('Choose a PNG or JPEG under 3 MB.');
      return app.core.invoke('pick_avatar',{id,bytes:Array.from(data)});
    },
    removeAvatar({id}) { return app.core.invoke('remove_avatar',{id}); },
    memorySnapshot(input={}) { return app.core.invoke('memory_snapshot',input); },
    memoryOpenView({personaId,section}) { return app.core.invoke('memory_open_view',{personaId,section}); },
    memoryLinkDiscord({personaId,linked}) { return app.core.invoke('memory_link_discord',{personaId,linked}); },
    exportCharacter(input) { return app.core.invoke('export_character',input); },
    importCharacter(input) { return app.core.invoke('import_character',input); },
    memoryConsent({personaId,enabled}) { return app.core.invoke('memory_set_consent',{personaId,enabled}); },
    memorySave({personaId,label,summary}) { return app.core.invoke('memory_save_note',{personaId,label,summary}); },
    personMemorySnapshot({personaId}) { return app.core.invoke('person_memory_snapshot',{personaId}); },
    personAliasSave({personaId,kind,value}) { return app.core.invoke('person_alias_save',{personaId,kind,value}); },
    personAliasForget({personaId,kind,value}) { return app.core.invoke('person_alias_forget',{personaId,kind,value}); },
    personFactForget({personaId,kind,label}) { return app.core.invoke('person_fact_forget',{personaId,kind,label}); },
    memoryClear({personaId}) { return app.core.invoke('memory_clear',{personaId}); },
    memoryForget({personaId,label}) { return app.core.invoke('memory_forget_note',{personaId,label}); },
    memoryForgetConversation({personaId,session}) { return app.core.invoke('memory_forget_conversation',{personaId,session}); },
    archiveHistory({query}) { return app.core.invoke('archive_history',{query}); },
    archiveSetConsent({personaId,enabled}) { return app.core.invoke('archive_set_consent',{personaId,enabled}); },
    archiveDelete({personaId,id}) { return app.core.invoke('archive_delete',{personaId,id}); },
    archiveClear({personaId}) { return app.core.invoke('archive_clear',{personaId}); },
    onArchiveWarning(callback) { return listen('soulbot:archive-warning',callback); },
    models() { return app.core.invoke('models'); },
    downloadModel({id}) { return app.core.invoke('download_model',{id}); },
    cancelModel({id}) { return app.core.invoke('cancel_model',{id}); },
    onModelUpdate(callback) { return listen('soulbot:model-update',callback); },
  });
})();

