'use strict';
(() => {
  const api=window.soulbot;
  if(typeof api?.personMemorySnapshot!=='function')return;
  const byId=id=>document.getElementById(id);
  const ui=Object.fromEntries([
    'person-memory','person-memory-feedback','person-display-name','person-alias-list','person-alias-empty',
    'person-alias-form','person-alias-kind','person-alias-value','person-alias-save','person-facts-empty','person-fact-list',
  ].map(id=>[id,byId(id)]));
  if(Object.values(ui).some(element=>!element))return;
  const aliasLabels={preferredName:'Preferred name',nickname:'Nickname',displayName:'Display name'};
  const factLabels={preference:'Preference',project:'Project',communicationStyle:'Communication',otherReviewed:'Reviewed fact'};
  const selected=()=>byId('character-form')?.dataset.personaId||'';
  const inMemory=()=>byId('character-form')?.dataset.coreView==='memory';
  function notice(text,error=false){ui['person-memory-feedback'].textContent=text;ui['person-memory-feedback'].dataset.error=String(error);}
  function errorText(error){return String(error?.message||error||'Could not load Person Memory.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0,320);}
  let current=null,seq=0,busy=false,visibleId='';
  function notifyCount(id,count){window.dispatchEvent(new CustomEvent('soulbot:person-memory-count',{detail:{personaId:id,count}}));}
  function record(){return current?.persons?.find(person=>person?.id==='desktop-owner');}
  function render(){
    const id=selected(),visible=!!id&&inMemory();
    ui['person-memory'].hidden=!visible;
    if(!visible)return;
    const loaded=current?.personaId===id;
    const person=loaded?record():null;
    ui['person-display-name'].textContent=person?.displayName||'You';
    ui['person-alias-list'].replaceChildren();ui['person-fact-list'].replaceChildren();
    const aliases=Array.isArray(person?.aliases)?person.aliases.filter(alias=>alias&&Object.hasOwn(aliasLabels,alias.kind)&&typeof alias.value==='string'):[];
    const facts=Array.isArray(person?.facts)?person.facts.filter(fact=>fact&&Object.hasOwn(factLabels,fact.kind)&&typeof fact.label==='string'&&typeof fact.summary==='string'):[];
    ui['person-alias-empty'].hidden=aliases.length>0;
    ui['person-facts-empty'].hidden=facts.length>0;
    if(loaded)notifyCount(id,aliases.length+facts.length);
    for(const key of ['person-alias-save','person-alias-kind','person-alias-value'])
      ui[key].disabled=busy||!loaded||typeof api.personAliasSave!=='function';
    for(const alias of aliases){
      const row=document.createElement('li');
      const copy=document.createElement('span');copy.textContent=aliasLabels[alias.kind]+': '+alias.value;
      const forget=document.createElement('button');forget.type='button';forget.className='button button-secondary button-small';
      forget.textContent='Forget';forget.setAttribute('aria-label','Forget '+aliasLabels[alias.kind]+' '+alias.value);
      forget.disabled=busy||typeof api.personAliasForget!=='function';
      forget.addEventListener('click',()=>{
        if(selected()!==id)return;
        if(window.confirm('Forget this name or alias for the selected companion?')!==true)return;
        void mutate(personaId=>api.personAliasForget({personaId,kind:alias.kind,value:alias.value}),'Alias forgotten.');
      });
      row.append(copy,forget);ui['person-alias-list'].append(row);
    }
    for(const fact of facts){
      const row=document.createElement('li');row.className='person-fact';
      const header=document.createElement('div');header.className='person-fact-heading';
      const info=document.createElement('div');
      const tag=document.createElement('span');tag.className='person-badge';tag.textContent=(fact.archived?'Secondary archive':'Active')+' \u00b7 '+factLabels[fact.kind];
      const label=document.createElement('strong');label.textContent=fact.label;
      info.append(tag,label);
      const forget=document.createElement('button');forget.type='button';forget.className='button button-secondary button-small';
      forget.textContent='Forget';forget.setAttribute('aria-label','Forget learned fact '+fact.label);
      forget.disabled=busy||typeof api.personFactForget!=='function';
      forget.addEventListener('click',()=>{
        if(selected()!==id)return;
        if(window.confirm('Forget this learned fact for the selected companion?')!==true)return;
        void mutate(personaId=>api.personFactForget({personaId,kind:fact.kind,label:fact.label}),'Learned fact forgotten.');
      });
      const summary=document.createElement('p');summary.textContent=fact.summary;
      header.append(info,forget);row.append(header,summary);
      const source=typeof fact.source==='string'?fact.source.replace(/[_-]+/g,' '):'';
      const confidence=typeof fact.confidence==='string'||Number.isFinite(fact.confidence)?String(fact.confidence):'';
      if(source||confidence){const meta=document.createElement('p');meta.className='device-note';meta.textContent=[source?'Source: '+source:'',confidence?'Confidence: '+confidence:''].filter(Boolean).join(' · ');row.append(meta);}
      if(typeof fact.evidence==='string'&&fact.evidence.trim()){
        const details=document.createElement('details');details.className='person-evidence';
        const heading=document.createElement('summary');heading.textContent='Evidence';
        const caption=document.createElement('p');caption.textContent=fact.evidence;
        details.append(heading,caption);row.append(details);
      }
      ui['person-fact-list'].append(row);
    }
  }
  async function refresh(){
    const id=selected(),version=++seq;
    if(!id||!inMemory()){current=null;render();return;}
    if(visibleId!==id){visibleId=id;current=null;ui['person-alias-value'].value='';}
    render();notice('Loading Person Memory…');
    try {
      const data=await api.personMemorySnapshot({personaId:id});
      if(version!==seq||selected()!==id||!inMemory())return;
      if(data?.personaId!==id||!Array.isArray(data.persons))throw new Error('The desktop host returned invalid Person Memory.');
      current=data;notice('');render();
    } catch(error){if(version===seq)notice(errorText(error),true);}
  }
  async function mutate(run,success){
    const id=selected();
    if(!id||!inMemory()||busy||current?.personaId!==id)return;
    const version=++seq;
    busy=true;render();notice('');
    try{
      const data=await run(id);
      if(version!==seq||selected()!==id||!inMemory())return;
      if(data?.personaId!==id||!Array.isArray(data.persons))throw new Error('The desktop host returned invalid Person Memory.');
      current=data;ui['person-alias-value'].value='';notice(success);
    }catch(error){if(version===seq)notice(errorText(error),true);}
    finally{busy=false;render();}
  }
  ui['person-alias-form'].addEventListener('submit',event=>{
    event.preventDefault();
    const kind=ui['person-alias-kind'].value,value=ui['person-alias-value'].value.trim();
    if(!Object.hasOwn(aliasLabels,kind)||!value||value.length>80||/[\u0000-\u001f\u007f]/u.test(value)){notice('Enter a name or alias up to 80 characters.',true);return;}
    void mutate(personaId=>api.personAliasSave({personaId,kind,value}),'Alias saved.');
  });
  window.addEventListener('soulbot:character-core-view',()=>void refresh());
  window.addEventListener('soulbot:character-editor-changed',()=>void refresh());
  window.addEventListener('soulbot:characters-updated',()=>void refresh());
  window.addEventListener('soulbot:memory-changed',()=>void refresh());
  void refresh();
})();
