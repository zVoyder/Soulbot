'use strict';
(() => {
  const api=window.soulbot;
  if (!api?.memorySnapshot) return;
  const byId=id=>document.getElementById(id);
  const panel=byId('desktop-memory-panel'), consent=byId('memory-consent'), list=byId('memory-notes');
  const message=byId('memory-feedback'), character=byId('memory-persona'), form=byId('memory-form');
  const label=byId('memory-label'), summary=byId('memory-summary'), save=byId('memory-save');
  const cancel=byId('memory-cancel'), clear=byId('memory-clear');
  if (![panel,consent,list,message,character,form,label,summary,save,cancel,clear].every(Boolean)) return;

  let current=null, working=false, seq=0, editing=null;
  const validLabel=/^[A-Za-z0-9][A-Za-z0-9_-]{0,79}$/;
  function notice(text, error=false){message.textContent=text;message.dataset.error=String(error);}
  function errorText(error){
    return String(error?.message||error||'Could not update local Memory.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0,320);
  }
  function cleanDraft(){
    editing=null;label.value='';summary.value='';label.readOnly=false;save.textContent='Save note';
  }
  function apply(snapshot){
    if (!snapshot||typeof snapshot.personaId!=='string') return;
    if (current?.personaId!==snapshot.personaId) {
      cleanDraft();
    }
    current=snapshot;
    panel.hidden=false;
    character.textContent='Active character: '+String(snapshot.personaName);
    render();
  }
  function render(){
    const selected=byId('character-form')?.dataset.personaId;
    const available=!!current && (selected===undefined || selected===current.personaId);
    panel.hidden=!available;
    const inactive=byId('memory-inactive');
    if(inactive) inactive.hidden=!current||!selected||available;
    const enabled=available && !!current?.enabled;
    const notes=Array.isArray(current?.notes)?current.notes:[];
    consent.textContent=enabled?'Disable Memory and delete notes':'Enable Memory';
    consent.disabled=!available||working;
    for(const field of [label,summary,save,cancel])field.disabled=!enabled||working;
    cancel.hidden=!editing;
    clear.disabled=!available||working||!notes.length||typeof api.memoryClear!=='function';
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
  }
  async function refresh(){
    const version=++seq;
    try{
      const data=await api.memorySnapshot();
      if(version===seq)apply(data);
    }catch(error){if(version===seq)notice(errorText(error),true);}
  }
  async function action(run,success){
    if(!current||working)return;
    const id=current.personaId,version=++seq;
    working=true;render();notice('');
    try{
      const result=await run(id);
      if(version!==seq||current?.personaId!==id||result?.personaId!==id)return;
      cleanDraft();apply(result);notice(success);
    }catch(error){if(version===seq)notice(errorText(error),true);}
    finally{working=false;render();}
  }
  consent.addEventListener('click',()=>{
    if(!current)return;
    const enable=!current.enabled;
    if(!enable&&window.confirm?.('Turn off Memory and permanently delete the active character’s local Memory notes?')!==true)return;
    void action(id=>api.memoryConsent({personaId:id,enabled:enable}),enable
      ?'Memory is enabled. Add notes you want this character to remember.'
      :'Memory is off and the active character’s local notes were deleted.');
  });
  form.addEventListener('submit',event=>{
    event.preventDefault();
    let key=label.value.trim(), value=summary.value.trim();
    if(!validLabel.test(key)||!value||/[\u0000-\u001f\u007f]/u.test(value)||value.length>480){
      notice('Use a simple label and a short, single-line note.',true);return;
    }
    void action(id=>api.memorySave({personaId:id,label:key,summary:value}),'Memory note saved.');
  });
  cancel.addEventListener('click',()=>{cleanDraft();render();notice('');});
  clear.addEventListener('click',()=>{
    if(!current||clear.disabled)return;
    if(window.confirm?.('Delete all local memory notes for this character? History and other characters will not change.')!==true)return;
    void action(id=>api.memoryClear({personaId:id}),'Memory cleared for this character.');
  });
  window.addEventListener('soulbot:character-editor-changed',()=>{cleanDraft();render();});
  document.querySelector('[data-screen="characters"]')?.addEventListener('click',()=>{void refresh();});
  window.addEventListener('soulbot:characters-updated',()=>{
    ++seq;current=null;cleanDraft();notice('');render();void refresh();
  });
  render();
  void refresh();
})();
