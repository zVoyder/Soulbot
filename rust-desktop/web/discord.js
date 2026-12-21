'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.discordStatus) return;
  const byId=id=>document.getElementById(id);
  const tab=document.querySelector('[data-screen="discord"]'), panel=byId('screen-discord');
  const form=byId('discord-config'), owner=byId('discord-owner'), guilds=byId('discord-guilds'), rooms=byId('discord-rooms');
  const start=byId('discord-start'), stop=byId('discord-stop'), configure=byId('discord-configure'), forget=byId('discord-forget');
  const status=byId('discord-status'), captions=byId('discord-captions');
  if (![tab,panel,form,owner,guilds,rooms,start,stop,configure,forget,status,captions].every(Boolean)) return;

  const phrases={
    off:'Discord hosting is off.', starting:'Preparing the Discord gateway…',
    gatewayTaskRunning:'Gateway task started. Check whether your bot is online in Discord.',
    stopping:'Stopping Discord hosting…', error:'Discord hosting stopped.',
  };
  const id=/^[1-9][0-9]{0,19}$/;
  const lines=text=>text.split(/\r?\n/).map(x=>x.trim()).filter(Boolean);
  let busy=false,phase='off',available=false,localMessage='';

  function render() {
    const running=['starting','gatewayTaskRunning','stopping'].includes(phase);
    for(const field of [owner,guilds,rooms,start,configure,forget]) field.disabled=!available||busy||running;
    stop.disabled=!available||busy||!running||phase==='stopping';
  }
  async function refresh() {
    try {
      const current=await api.discordStatus();
      if(!current?.available)return;
      available=true;tab.hidden=false;phase=current.phase;
      if(phase==='off'||phase==='error')caps();
      status.textContent=current.error||localMessage||phrases[phase]||phrases.error;
      render();
    } catch { /* Older builds may not include native Discord hosting. */ }
  }
  function caps(){captions.replaceChildren();}
  async function action(run) {
    if(!available||busy)return;
    busy=true;localMessage='';render();
    try {localMessage=await run()||'';}
    catch(error){localMessage=String(error?.message||error||'Discord action failed.').slice(0,320);}
    finally{busy=false;await refresh();render();}
  }
  configure.addEventListener('click',()=>void action(async()=>await api.discordConfigure()
    ?'Bot token saved in Windows Credential Manager.':'Token entry canceled.'));
  forget.addEventListener('click',()=>void action(async()=>{await api.discordForget();return 'Stored bot token removed.';}));
  stop.addEventListener('click',()=>void action(async()=>{caps();await api.discordStop();}));
  form.addEventListener('submit',event=>{
    event.preventDefault();
    void action(async()=>{
      const selectedGuilds=lines(guilds.value);
      const selectedRooms=lines(rooms.value).map(line=>line.split(':').map(piece=>piece.trim()));
      if(!id.test(owner.value.trim())||!selectedGuilds.length||!selectedGuilds.every(value=>id.test(value))
        ||!selectedRooms.length||!selectedRooms.every(pair=>pair.length===2&&pair.every(value=>id.test(value))&&selectedGuilds.includes(pair[0]))) {
        throw new Error('Enter exact account and server IDs, and at least one approved server:voice channel pair.');
      }
      await api.discordStart({owner:owner.value.trim(),guilds:selectedGuilds,rooms:selectedRooms});
    });
  });
  api.onDiscordCaption?.(caption=>{
    if(!available||phase!=='gatewayTaskRunning'||panel.hidden||typeof caption?.text!=='string')return;
    const item=document.createElement('li');
    item.textContent='Speaker '+String(caption.speaker)+' · Room '+String(caption.channel)+': '+caption.text.slice(0,8000);
    captions.append(item);
    while(captions.childElementCount>20)captions.firstElementChild.remove();
  });
  tab.addEventListener('click',()=>{localMessage='';void refresh();});
  void refresh().then(()=>{if(available)window.setInterval(()=>{void refresh();},1200);});
})();
