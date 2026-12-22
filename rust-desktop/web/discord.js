'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.discordStatus || !api?.discordInvite) return;
  const tab=document.querySelector('[data-screen="discord"]');
  const invite=document.getElementById('discord-invite');
  const status=document.getElementById('discord-status');
  const live=document.getElementById('discord-live-history');
  const captions=document.getElementById('discord-captions');
  if (![tab,invite,status].every(Boolean)) return;
  const phrases={
    off:'Invite your Soulbot to any server you manage.',
    starting:'Connecting to Discord…',
    gatewayTaskRunning:'Local host running. Confirm the bot is online in Discord.',
    stopping:'Disconnecting from Discord…',
    error:'Discord hosting stopped.',
  };
  let busy=false,phase='off',available=false,localMessage='';
  function render(){
    invite.disabled=!available||busy||phase==='stopping';
    invite.textContent=busy?'Opening Discord…':'Invite to Server';
  }
  async function refresh(){
    try{
      const current=await api.discordStatus();
      if(!current?.available)return;
      available=true;tab.hidden=false;phase=current.phase;
      if(live)live.hidden=phase!=='gatewayTaskRunning';
      if(phase!=='gatewayTaskRunning')captions?.replaceChildren();
      status.textContent=current.error||localMessage||phrases[phase]||phrases.error;
      render();
    }catch{/* Older builds may not include native Discord hosting. */}
  }
  invite.addEventListener('click',async()=>{
    if(!available||busy||phase==='stopping')return;
    busy=true;localMessage='';render();
    try{localMessage=await api.discordInvite()||'Choose a server in Discord to finish the invitation.';}
    catch(error){localMessage=String(error?.message||error||'Could not open Discord.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  });
  api.onDiscordCaption?.(caption=>{
    if(phase!=='gatewayTaskRunning'||!captions||typeof caption?.text!=='string')return;
    const item=document.createElement('li');
    item.textContent='Speaker '+String(caption.speaker)+' · Room '+String(caption.channel)+': '+caption.text.slice(0,8000);
    captions.append(item);
    while(captions.childElementCount>20)captions.firstElementChild.remove();
  });
  tab.addEventListener('click',()=>{localMessage='';void refresh();});
  void refresh().then(()=>{if(available)window.setInterval(()=>{void refresh();},1200);});
})();
