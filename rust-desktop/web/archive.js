'use strict';
(() => {
  const api=window.soulbot;
  const byId=id=>document.getElementById(id);
  const fields=Object.fromEntries(['history-persona','history-consent','history-clear','history-search-form',
    'history-query','history-search','history-feedback','history-entries','history-empty','history-talk-warning'
  ].map(id=>[id,byId(id)]));
  const historyNav=document.querySelector('[data-screen="history"]');
  if(!historyNav || !api?.archiveHistory)return;
  let personaId=null, enabled=false, busy=false, loaded=false, lastCount=0;
  let shownQuery='', displayedRows=[];
  function say(message,error=false){
    const node=fields['history-feedback'];node.textContent=message;node.dataset.error=String(error);
  }
  function cleanError(error){
    return String(error?.message||error||'Could not update local history.').replace(/^Error invoking remote method '[^']+':\s*/,'').slice(0,320);
  }
  function updateControls(){
    fields['history-consent'].textContent=enabled?'Pause saving captions':'Resume saving captions';
    fields['history-consent'].disabled=busy||!loaded;
    fields['history-search'].disabled=busy||!loaded;
    fields['history-query'].disabled=busy||!loaded;
    fields['history-clear'].disabled=busy||!loaded;
    for(const button of displayedRows)button.disabled=busy||!loaded;
  }
  function applyHistory(data){
    if(!data||typeof data.personaId!=='string'||typeof data.personaName!=='string'||
      typeof data.archiveEnabled!=='boolean'||!Array.isArray(data.entries))throw new Error('Local history was not returned by the host.');
    personaId=data.personaId;enabled=data.archiveEnabled;loaded=true;
    fields['history-persona'].textContent='Active character: '+data.personaName;
    const target=fields['history-entries'];
    target.replaceChildren();
    displayedRows=[];lastCount=0;
    for(const item of data.entries){
      if(!item||typeof item.id!=='string'||typeof item.text!=='string'||!Number.isFinite(item.timestampMs))continue;
      lastCount+=1;
      const row=document.createElement('li'), body=document.createElement('div'), content=document.createElement('p');
      const time=document.createElement('time'),remove=document.createElement('button');
      const date=new Date(item.timestampMs);
      if(!Number.isNaN(date.getTime())){
        time.dateTime=date.toISOString();
        time.textContent=date.toLocaleString();
      }
      content.textContent=item.text;
      body.append(time,content);
      remove.type='button';remove.className='button button-secondary button-small';remove.textContent='Delete';
      remove.setAttribute('aria-label','Delete caption '+lastCount);
      remove.addEventListener('click',()=>void mutate(async()=>{
        if(!window.confirm('Delete this caption from local history?'))return null;
        return await api.archiveDelete({personaId,id:item.id})?'Caption deleted.':'The caption was already gone.';
      }));
      row.append(body,remove);target.append(row);displayedRows.push(remove);
    }
    fields['history-empty'].hidden=lastCount>0;
    fields['history-empty'].textContent=shownQuery?'No captions match this search.':'No saved captions for this character.';
  }
  async function load(query=shownQuery){
    if(busy)return;
    busy=true;updateControls();say('Loading local history…');
    try {
      shownQuery=query.trim();
      applyHistory(await api.archiveHistory({query:shownQuery}));
      say('');
    } catch (error) {
      loaded=false;personaId=null;enabled=false;
      fields['history-persona'].textContent='';
      fields['history-entries'].replaceChildren();
      fields['history-empty'].hidden=false;
      fields['history-empty'].textContent='Local history could not be loaded.';
      say(cleanError(error),true);
    } finally {busy=false;updateControls();}
  }
  async function mutate(action){
    if(busy||!loaded||!personaId)return;
    busy=true;updateControls();
    try {
      const result=await action();
      if(result===null)return;
      applyHistory(await api.archiveHistory({query:shownQuery}));
      say(result);
    } catch(error) {
      try{applyHistory(await api.archiveHistory({query:shownQuery}));}
      catch{loaded=false;personaId=null;fields['history-entries'].replaceChildren();}
      say(cleanError(error),true);
    } finally {busy=false;updateControls();}
  }

  historyNav.addEventListener('click',()=>void load());
  fields['history-search-form'].addEventListener('submit',event=>{
    event.preventDefault();
    void load(fields['history-query'].value);
  });
  fields['history-consent'].addEventListener('click',()=>{
    const desired=!enabled;
    void mutate(async()=>{
      await api.archiveSetConsent({personaId,enabled:desired});
      return desired?'Caption saving resumes for this character the next time you start Talk.':
        'Saving is off. Existing captions stay until you delete them.';
    });
  });
  fields['history-clear'].addEventListener('click',()=>void mutate(async()=>{
    if(!window.confirm('Delete all saved desktop captions for this character, including captions outside the search results?'))return null;
    const count=await api.archiveClear({personaId});
    return count?'Deleted '+count+' saved captions.':'There were no saved captions.';
  }));
  api.onArchiveWarning?.(message=>{
    const warning=fields['history-talk-warning'];
    warning.textContent=String(message||'Could not save final speech to local history.').slice(0,320);
    warning.hidden=false;
  });
  updateControls();
})();

