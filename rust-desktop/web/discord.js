'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.discordStatus || !api?.discordInvite) return;
  const tab=document.querySelector('[data-screen="discord"]');
  const invite=document.getElementById('discord-invite');
  const status=document.getElementById('discord-status');
  const host=document.getElementById('discord-host');
  const configure=document.getElementById('discord-configure');
  const portal=document.getElementById('discord-portal');
  const live=document.getElementById('discord-live-history');
  const captions=document.getElementById('discord-captions');
  const transport=document.getElementById('discord-transport'),counters=document.getElementById('discord-transport-counters');
  if (![tab,invite,status].every(Boolean)) return;
  const phrases={
    off:'Offline. Start hosting before using the bot in Discord.',
    starting:'Connecting to Discord…',
    gatewayTaskRunning:'Online. Use /join in Discord to enter your voice channel.',
    stopping:'Disconnecting from Discord…',
    error:'Discord hosting stopped.',
  };
  let busy=false,phase='off',available=false,localMessage='',turnState='',actionState='',request=0,published='',captionPersona=null;
  const turnLabels={transcribing:'Recognizing speech',thinking:'Preparing reply',speaking:'Playing voice',
    tooShort:'Voice was too short or quiet for recognition',asrFailed:'Local speech recognition failed',noSpeech:'No speech recognized',
    notAddressed:'Recognized speech, but no direct request in this room',contextDecisionFailed:'Configured context model returned an invalid decision or was unavailable',replyOrVoiceFailed:'Reply or voice generation failed',playbackFailed:'Discord voice playback failed',summaryQueued:'Preparing conversation summary for Discord chat',summaryPosted:'Conversation summary posted in Discord chat',summaryDenied:'Summary not sent: permission or room changed',summaryUnconfirmed:'Summary delivery could not be confirmed',summaryFailed:'Could not prepare conversation summary',messageQueued:'Preparing Discord chat message',messagePosted:'Message posted in Discord chat',messageDenied:'Message not sent: permission or room changed',messageUnconfirmed:'Message delivery could not be confirmed',voiceControlQueued:'Applying voice command',voiceControlDenied:'Voice command denied: host or current consent required',voiceControlUnconfirmed:'Voice command could not be confirmed',voiceMuted:'Soulbot muted its voice output; still listening',voiceUnmuted:'Soulbot voice unmuted',voiceStopped:'Soulbot stopped speaking',voiceLeft:'Soulbot left the current voice channel'};
  function render(){
    invite.disabled=!available||busy||phase==='stopping';
    invite.textContent=busy?'Please wait…':'Invite to Server';
    if(host){
      host.textContent=phase==='gatewayTaskRunning'?'Stop hosting':phase==='starting'?'Connecting…':phase==='stopping'?'Disconnecting…':'Start hosting';
      host.disabled=!available||busy||!api.discordStart||!api.discordStop||phase==='starting'||phase==='stopping';
    }
    if(configure)configure.disabled=!available||busy||!api.discordConfigure||!['off','error'].includes(phase);
    if(portal)portal.disabled=!available||busy||!api.discordPortal;
  }
  async function refresh(){
    const revision=++request;
    try{
      const current=await api.discordStatus();
      if(revision!==request||!current?.available)return;
      available=true;tab.hidden=false;
      if(phase!==current.phase){localMessage='';turnState='';actionState='';}
      phase=current.phase;
      if(live)live.hidden=phase!=='gatewayTaskRunning';
      if(transport)transport.hidden=phase!=='gatewayTaskRunning'||!current.diagnostics;
      if(counters&&current.diagnostics){
        const d=current.diagnostics,number=v=>Number.isSafeInteger(v)&&v>=0?v:'—';
        counters.textContent=d.routeActive===false?'No active voice channel. Use /join in Discord.':
          `${number(d.speakingPackets)} incoming packets · ${number(d.unknownSpeakers)} unidentified packets · ${number(d.eligiblePackets)} consented packets · ${number(d.decodedPackets)} decoded packets · ${number(d.queuedFrames)} queued frames · ${number(d.droppedFrames)} dropped frames${turnState?' | '+turnState:''}${actionState?' | '+actionState:''}`;
      }
      if(captionPersona!==current.personaRevision||phase!=='gatewayTaskRunning'||current.switchingCompanion)captions?.replaceChildren();
      captionPersona=current.personaRevision;
      const active=phase==='gatewayTaskRunning'||phase==='starting'||phase==='stopping';
      const hosted=active&&current.hostedCompanion;
      const hostMessage=current.switchingCompanion?'Switching Companion…':current.companionUnavailable?
        'Companion unavailable. Check its packages or switch to another Companion.':hosted&&phase==='gatewayTaskRunning'&&current.voiceJoined?
        `${hosted} is online in Discord voice.`:hosted&&phase==='gatewayTaskRunning'?
        `${hosted} is hosting. Use /join in Discord to connect to voice.`:'';
      status.textContent=current.error||localMessage||hostMessage||phrases[phase]||phrases.error;
      const next=JSON.stringify([phase,current.personaRevision,current.switchingCompanion,current.companionUnavailable,current.hostingSelected,current.voiceJoined]);
      if(next!==published){published=next;window.dispatchEvent?.(new CustomEvent('soulbot:discord-status',{detail:current}));}
      render();
    }catch{/* Older builds may not include native Discord hosting. */}
  }
  host?.addEventListener('click',async()=>{
    if(host.disabled||busy)return;
    busy=true;localMessage='';render();
    try{
      if(phase==='gatewayTaskRunning'){await api.discordStop();}
      else if(phase==='off'||phase==='error'){await api.discordStart();}
    }catch(error){localMessage=String(error?.message||error||'Could not connect the local host.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  });
  configure?.addEventListener('click',async()=>{
    if(configure.disabled||!api.discordConfigure)return;
    busy=true;localMessage='';render();
    try{localMessage=await api.discordConfigure()?'Bot token saved securely. You can now invite your bot.':'Token entry cancelled.';}
    catch(error){localMessage=String(error?.message||error||'Could not open Windows Security.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  });
  portal?.addEventListener('click',async()=>{
    if(portal.disabled||!api.discordPortal)return;
    busy=true;localMessage='';render();
    try{await api.discordPortal();localMessage='Developer Portal opened. Create your bot there, then enter its token here.';}
    catch(error){localMessage=String(error?.message||error||'Could not open Discord.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  });
  invite.addEventListener('click',async()=>{
    if(!available||busy||phase==='stopping')return;
    busy=true;localMessage='';render();
    try{localMessage=await api.discordInvite()||'Choose a server in Discord to finish the invitation.';}
    catch(error){localMessage=String(error?.message||error||'Could not open Discord.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  });
  api.onDiscordTurnState?.(state=>{if(phase==='gatewayTaskRunning'&&typeof state==='string'&&Object.hasOwn(turnLabels,state)){if(state.startsWith('summary')||state.startsWith('message'))actionState=turnLabels[state];else turnState=turnLabels[state];}});
  api.onDiscordCaption?.(caption=>{
    if(phase!=='gatewayTaskRunning'||!captions||typeof caption?.text!=='string'||(captionPersona&&caption.personaRevision!==captionPersona))return;
    const item=document.createElement('li');
    item.textContent=(caption.role==='assistant'?'Companion':'Speaker '+String(caption.speaker))+' · Room '+String(caption.channel)+': '+caption.text.slice(0,8000)+(caption.role==='assistant'&&typeof caption.modelLabel==='string'?' · '+caption.modelLabel.slice(0,200):'');
    captions.append(item);
    while(captions.childElementCount>20)captions.firstElementChild.remove();
  });
  tab.addEventListener('click',()=>{localMessage='';void refresh();});
  window.addEventListener?.('soulbot:characters-updated',()=>{published='';void refresh();});
  void refresh().then(()=>{if(available)window.setInterval(()=>{void refresh();},1200);});
})();
