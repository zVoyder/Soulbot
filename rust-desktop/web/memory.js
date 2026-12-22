'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.memorySnapshot) return;
  const byId=id=>document.getElementById(id);
  const panel=byId('desktop-memory-panel'), consent=byId('memory-consent'), list=byId('memory-notes');
  const message=byId('memory-feedback'), character=byId('memory-persona'), form=byId('memory-form');
  const label=byId('memory-label'), summary=byId('memory-summary'), save=byId('memory-save');
  const cancel=byId('memory-cancel'), clear=byId('memory-clear');
  if (![panel,consent,message,character,clear].every(Boolean)) return;
  const legacyEditor=[list,form,label,summary,save,cancel].every(Boolean);

  const openLinks=[['primary',byId('memory-open-primary')],['secondary',byId('memory-open-secondary')],['people',byId('memory-open-people')]];
  const manage=byId('memory-manage');
  let current=null, working=false, seq=0, editing=null, personCount=0;
  const validLabel=/^[A-Za-z0-9][A-Za-z0-9_-]{0,79}$/;
  function notice(text, error=false){message.textContent=text;message.dataset.error=String(error);}
  function errorText(error){
    return String(error?.message||error||'Could not update local Memory.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0,320);
  }
  function cleanDraft(){
    editing=null;if(!legacyEditor)return;label.value='';summary.value='';label.readOnly=false;save.textContent='Save note';
  }
  function selectedId(){return byId('character-form')?.dataset.personaId;}
  function selectedView(){return byId('character-form')?.dataset.coreView;}
  function apply(snapshot){
    if (!snapshot||typeof snapshot.personaId!=='string'||(selectedId()!==undefined&&selectedId()!==snapshot.personaId)) return;
    if (current?.personaId!==snapshot.personaId) {
      cleanDraft();
    }
    current=snapshot;
    character.textContent='Memory of '+String(snapshot.personaName);
    render();
  }
  function render(){
    const selected=selectedId(), view=selectedView();
    const available=!!current && (selected===undefined || selected===current.personaId);
    const visible=(legacyEditor&&view===undefined)||view==='memory';
    // Keep the selected character's panel mounted while loading so errors are readable.
    panel.hidden=!visible||selected==='';
    if(!available)character.textContent=selected?'Loading selected character’s Memory…':'Choose a saved character.';

    const inactive=byId('memory-inactive');
    if(inactive) inactive.hidden=!visible||selected!=='';
    const enabled=available && !!current?.enabled;
    const notes=available&&Array.isArray(current?.notes)?current.notes:[];
    const conversations=available&&Array.isArray(current?.conversations)?current.conversations:[];
    consent.textContent=enabled?'Disable Memory and delete saved memories':'Enable Memory';
    consent.disabled=!available||working;
    for(const [,button] of openLinks){if(button)button.disabled=!enabled||working||typeof api.memoryOpenView!=='function';}
    clear.disabled=!available||working||(legacyEditor?!notes.length&&!personCount&&!conversations.length:!enabled&&!notes.length&&!conversations.length)||typeof api.memoryClear!=='function';
    if(!legacyEditor)return;
    for(const field of [label,summary,save,cancel])field.disabled=!enabled||working;
    cancel.hidden=!editing;
    list.replaceChildren();
    for(const note of notes){
      if(typeof note?.label!=='string'||typeof note?.summary!=='string')continue;
      const row=document.createElement('li');
      const heading=document.createElement('strong');heading.textContent=note.label;
      const caption=document.createElement('p');caption.textContent=note.summary;
      const actions=document.createElement('div');actions.className='button-group';
      const edit=document.createElement('button');edit.type='button';edit.textContent='Edit';
      const remove=document.createElement('button');remove.type='button';remove.textContent='Delete';
      for(const button of [edit,remove]){
        button.className='button button-secondary button-small';button.disabled=working||!enabled;
      }
      edit.addEventListener('click',()=>{
        editing=note.label;label.value=note.label;summary.value=note.summary;label.readOnly=true;
        save.textContent='Save changes';cancel.hidden=false;summary.focus?.();
      });
      remove.addEventListener('click',()=>{
        if(window.confirm?.('Delete this character memory note?')!==true)return;
        void action(id=>api.memoryForget({personaId:id,label:note.label}),'Memory note deleted.');
      });
      actions.append(edit,remove);row.append(heading,caption,actions);list.append(row);
    }
    const primary=conversations.filter(entry=>!entry.archiveLevel), secondary=conversations.filter(entry=>entry.archiveLevel>0);
    for(const [tier,entries] of [['Primary conversation summaries',primary],['Secondary archive',secondary]]){
      if(!entries.length)continue;
      const section=document.createElement('li');const title=document.createElement('strong');title.textContent=tier;section.append(title);list.append(section);
      for(const entry of entries){
        if(typeof entry?.session!=='string'||typeof entry?.summary!=='string')continue;
        const row=document.createElement('li');const heading=document.createElement('strong');
        const date=value=>Number.isFinite(value)?new Date(value*1000).toLocaleString():'';
        const when=date(entry.updatedAt),first=date(entry.firstAt),last=date(entry.lastAt);
        heading.textContent=entry.archiveLevel?`Grouped conversations${first&&last?` \u00b7 ${first} to ${last}`:''}`:(when?`Conversation \u00b7 ${when}`:'Conversation');
        const caption=document.createElement('p');caption.textContent=entry.summary;
        const detail=document.createElement('small');
        detail.textContent=entry.archiveLevel?`Extractive archive \u00b7 level ${entry.archiveLevel} \u00b7 ${entry.sessions} calls \u00b7 ${entry.covered} messages`:`${entry.semantic?'Local summary':'Local extractive summary'} \u00b7 ${entry.covered} messages`;
        const actions=document.createElement('div');actions.className='button-group';
        const remove=document.createElement('button');remove.type='button';remove.textContent='Delete';remove.className='button button-secondary button-small';
        remove.disabled=working||!enabled||typeof api.memoryForgetConversation!=='function';
        remove.addEventListener('click',()=>{if(window.confirm?.(entry.archiveLevel?'Delete this entire grouped archive summary?':'Delete this conversation summary?')!==true)return;void action(id=>api.memoryForgetConversation({personaId:id,session:entry.session}),'Conversation summary deleted.');});
        actions.append(remove);row.append(heading,caption,detail,actions);list.append(row);
      }
    }
  }
  async function refresh(){
    const version=++seq, id=selectedId();
    if(id===''||(!legacyEditor&&selectedView()!=='memory')){current=null;render();return;}
    try{
      const data=await api.memorySnapshot(id===undefined?undefined:{personaId:id});
      if(version===seq&&selectedId()===id)apply(data);
    }catch(error){if(version===seq)notice(errorText(error),true);}
  }
  async function action(run,success){
    if(!current||working||selectedId()!==undefined&&selectedId()!==current.personaId)return;
    const id=current.personaId,version=++seq;
    working=true;render();notice('');
    try{
      const result=await run(id);
      if(version!==seq||current?.personaId!==id||result?.personaId!==id)return;
      cleanDraft();apply(result);notice(success);
      window.dispatchEvent(new Event('soulbot:memory-changed'));
    }catch(error){if(version===seq)notice(errorText(error),true);}
    finally{working=false;render();}
  }
  for(const [section,button] of openLinks){
    button?.addEventListener('click',async()=>{
      if(!current||!current.enabled||working||button.disabled||typeof api.memoryOpenView!=='function'||selectedId()!==undefined&&selectedId()!==current.personaId)return;
      const id=current.personaId,version=seq;
      working=true;render();notice('');
      try{
        await api.memoryOpenView({personaId:id,section});
        if(version===seq&&current?.personaId===id)notice('Opened local Markdown snapshot.');
      }catch(error){if(version===seq)notice(errorText(error),true);}
      finally{working=false;render();}
    });
  }
  consent.addEventListener('click',()=>{
    if(!current)return;
    const enable=!current.enabled;
    if(!enable&&window.confirm?.('Turn off Memory and permanently delete this character’s local notes and conversation summaries?')!==true)return;
    void action(id=>api.memoryConsent({personaId:id,enabled:enable}),enable
      ?'Memory is enabled.'
      :'Memory is off and this character’s local notes and summaries were deleted.');
  });
  form?.addEventListener('submit',event=>{
    event.preventDefault();
    let key=label.value.trim(), value=summary.value.trim();
    if(!validLabel.test(key)||!value||/[\u0000-\u001f\u007f]/u.test(value)||value.length>480){
      notice('Use a simple label and a short, single-line note.',true);return;
    }
    void action(id=>api.memorySave({personaId:id,label:key,summary:value}),'Memory note saved.');
  });
  cancel?.addEventListener('click',()=>{cleanDraft();render();notice('');});
  clear.addEventListener('click',()=>{
    if(!current||clear.disabled)return;
    if(window.confirm?.('Delete all Memory for this character, including conversation summaries, manual notes, aliases and learned facts? History and other characters will not change.')!==true)return;
    void action(id=>api.memoryClear({personaId:id}),'Memory cleared for this character.');
  });
  window.addEventListener('soulbot:character-editor-changed',()=>{
    ++seq;current=null;personCount=0;cleanDraft();notice('');if(manage)manage.open=false;render();void refresh();
  });
  window.addEventListener('soulbot:character-core-view',()=>{
    render();
    if(selectedView()==='memory')void refresh();
  });
  document.querySelector('[data-screen="characters"]')?.addEventListener('click',()=>{void refresh();});
  window.addEventListener('soulbot:characters-updated',()=>{
    ++seq;current=null;personCount=0;cleanDraft();notice('');render();void refresh();
  });
  window.addEventListener('soulbot:person-memory-count',event=>{
    if(event.detail?.personaId===selectedId()){personCount=Number.isFinite(event.detail.count)?event.detail.count:0;render();}
  });
  render();
  void refresh();
})();
