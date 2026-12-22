'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.discordStatus || !api?.discordInvite) return;
  const tab=document.querySelector('[data-screen="discord"]');
  const invite=document.getElementById('discord-invite');
  const status=document.getElementById('discord-status');
  const configure=document.getElementById('discord-configure');
  const portal=document.getElementById('discord-portal');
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
    invite.textContent=busy?'Please wait…':'Invite to Server';
    if(configure)configure.disabled=!available||busy||!api.discordConfigure||!['off','error'].includes(phase);
    if(portal)portal.disabled=!available||busy||!api.discordPortal;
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
