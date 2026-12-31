'use strict';
(() => {
  const api=window.soulbot;
  const byId=id=>document.getElementById(id);
  const nav=[...document.querySelectorAll('#workspace-nav [data-screen]')];
  const pages=Object.fromEntries(nav.map(button=>[button.dataset.screen,byId('screen-'+button.dataset.screen)]));
  const controls=Object.fromEntries([
    'talk-character','talk-avatar','sidebar-character-list','sidebar-characters-empty','sidebar-character-feedback','character-form','character-fields','character-editor-title','character-profile-panel','character-soul-panel','character-pillars','character-feedback','new-character',
    'character-list','characters-empty','character-name','character-family','character-display','character-soul','soul-description-count','soul-pillars-count','soul-limit-note',
    'character-language','character-advanced','clone-detail-option','clone-reference-detail','character-model','character-stt','character-voice','avatar-preview','avatar-note','avatar-file','pick-avatar','remove-avatar',
    'save-character','activate-character','delete-character','open-profile','open-soul','open-memory','core-character-name','core-character-status','export-menu','export-character','export-profile','export-with-memory','import-character','import-character-file','refresh-models','models-feedback','model-list','models-empty','packages-llm','packages-stt','packages-tts',
    'package-tab-llm','package-tab-stt','package-tab-tts','package-section-llm','package-section-stt','package-section-tts','package-search-llm','package-search-stt','package-search-tts','package-empty-llm','package-empty-stt','package-empty-tts',
  ].map(id=>[id,byId(id)]));
  const fieldIds=['character-name','character-family','character-display','character-soul','character-model','character-stt','character-voice','character-pillars','character-language'];
  const downloadStates={available:'Available',downloading:'Downloading',installed:'Installed',error:'Download error',external:'External engine'};
  const kindLabels={llm:'Language model',stt:'Speech recognition',tts:'Voice'};
  const packageKinds=['llm','stt','tts'];
  const languageChoices=[
    ['it','Italiano','Italian'],['en','English','English'],['de','Deutsch','German'],['fr','Français','French'],['es','Español','Spanish'],
    ['pt','Português','Portuguese'],['ru','Русский','Russian'],['ja','日本語','Japanese'],['zh','中文','Chinese'],['ko','한국어','Korean'],
    ['ar','العربية','Arabic'],['hi','हिन्दी','Hindi'],['nl','Nederlands','Dutch'],['pl','Polski','Polish'],['tr','Türkçe','Turkish'],
    ['sv','Svenska','Swedish'],['ro','Română','Romanian'],['cs','Čeština','Czech'],['el','Ελληνικά','Greek'],['yue','廣東話','Cantonese'],
    ['id','Bahasa Indonesia','Indonesian'],['th','ไทย','Thai'],['vi','Tiếng Việt','Vietnamese'],['ms','Bahasa Melayu','Malay'],
    ['da','Dansk','Danish'],['fi','Suomi','Finnish'],['fil','Filipino','Filipino'],['fa','فارسی','Persian'],['hu','Magyar','Hungarian'],['mk','Македонски','Macedonian'],
  ];
  const qwenCloneLanguages=['zh','en','ja','ko','de','fr','ru','pt','es','it'];
  const engineOnly=new Set(['qwen3-tts-base-1.7b','qwen-native-tts-0.6b-q4','qwen-native-tts-base-1.7b-q4','qwen3-tts-llama-base-1.7b-q4','linnet-en-35m']);
  let activePackageKind='llm';
  const isFn=name=>typeof api?.[name]==='function';
  let coreView='profile';
  let activeTab='talk', snapshot={activeId:null,items:[]};
  let draftId=null, draftReady=false, dirty=false, busy=false, loadingCharacters;
  let loadingModels, revisions=0, modelSignature;
  const models=new Map(), modelRevisions=new Map(), modelCards=new Map(), modelActions=new Map();

  function cleanError(error) {
    return String(error?.message||error||'The operation failed.').replace(/^Error invoking remote method '[^']+':\s*/, '').slice(0,420);
  }
  function feedback(area,text,error=false) {
    const node=controls[area+'-feedback'];node.textContent=text;node.dataset.error=String(error);
  }
  function pauseTalk() { window.dispatchEvent(new Event('soulbot:pause-talk')); }
  let transitionEpoch=0;
  const pageAnimations=new Map();
  function settlePage(page,hidden) {
    page.hidden=hidden;page.inert=hidden;
    if(hidden)page.setAttribute('aria-hidden','true');else page.removeAttribute('aria-hidden');
    page.classList?.remove('page-leaving');
  }
  function showPage(which) {
    if(which===activeTab||!Object.hasOwn(pages,which))return;
    const outgoing=pages[activeTab],incoming=pages[which],epoch=++transitionEpoch;
    if(activeTab==='talk')pauseTalk();
    activeTab=which;
    for(const animation of pageAnimations.values())animation.cancel?.();
    pageAnimations.clear();
    const reduced=window.matchMedia?.('(prefers-reduced-motion: reduce)').matches===true;
    const animate=!reduced&&typeof outgoing?.animate==='function'&&typeof incoming?.animate==='function';
    for(const button of nav) {
      const isCurrent=button.dataset.screen===which;
      if(isCurrent)button.setAttribute('aria-current','page');else button.removeAttribute('aria-current');
      const page=pages[button.dataset.screen];
      settlePage(page,!isCurrent);
      // A fading-out view is visually present for 150 ms, but is immediately
      // inert and aria-hidden; microphone stop and category selection do not wait.
      if(animate&&page===outgoing){page.hidden=false;page.inert=true;page.setAttribute('aria-hidden','true');page.classList?.add('page-leaving');}
    }
    if(animate){
      const fadeOut=outgoing.animate([{opacity:1},{opacity:0}],{duration:150,easing:'ease-out',fill:'forwards'});
      const fadeIn=incoming.animate([{opacity:0,transform:'translateY(3px)'},{opacity:1,transform:'translateY(0)'}],{duration:170,easing:'ease-out'});
      pageAnimations.set(outgoing,fadeOut);pageAnimations.set(incoming,fadeIn);
      void fadeOut.finished.then(()=>{
        if(epoch===transitionEpoch&&pages[activeTab]!==outgoing)settlePage(outgoing,true);
      }).catch(()=>undefined);
      void fadeIn.finished.catch(()=>undefined);
    }
    if(which==='characters'){void loadCharacters();void loadModels();}
    if(which==='models')void loadModels();
    const pageEvent=typeof CustomEvent==='function'?new CustomEvent('soulbot:workspace-page',{detail:{screen:which}}):Object.assign(new Event('soulbot:workspace-page'),{detail:{screen:which}});
    window.dispatchEvent(pageEvent);
  }

  function display(item) {
    return item?.displayName || [item?.name,item?.familyName].filter(Boolean).join(' ') || 'Unnamed companion';
  }
  function avatar(target,item) {
    const name=display(item);
    const url=item?.avatarDataUrl;
    target.replaceChildren();
    if(typeof url==='string' && url.length<=4_000_000 &&
       /^data:image\/(?:png|jpeg);base64,[A-Za-z0-9+/]+={0,2}$/i.test(url)) {
      const image=document.createElement('img');image.alt='';image.src=url;target.append(image);
    } else {
      target.textContent=name.split(/\s+/).slice(0,2).map(word=>Array.from(word)[0]||'').join('').toUpperCase();
    }
  }
  const find=id=>snapshot.items.find(item=>item.id===id);
  const sidebarButtons=new Map();
  function sidebarFeedback(text,error=false){
    const message=controls['sidebar-character-feedback'];
    message.textContent=text;message.dataset.error=String(error);
  }
  function paintSidebar(){
    sidebarButtons.clear();
    const list=controls['sidebar-character-list'],fragment=document.createDocumentFragment();
    for(const item of snapshot.items){
      const row=document.createElement('li'),button=document.createElement('button');
      button.type='button';button.className='sidebar-character';
      button.setAttribute('aria-pressed',String(item.id===snapshot.activeId));
      button.setAttribute('aria-label','Talk to '+display(item));button.title=display(item);
      button.disabled=busy||!isFn('activateCharacter');
      const picture=document.createElement('span');picture.className='avatar sidebar-avatar';picture.setAttribute('aria-hidden','true');avatar(picture,item);
      const text=document.createElement('span');text.className='sidebar-character-name';text.textContent=display(item);
      const marker=document.createElement('span');marker.className='sidebar-active-marker';marker.setAttribute('aria-hidden','true');
      button.append(picture,text,marker);row.append(button);fragment.append(row);sidebarButtons.set(item.id,button);
      button.addEventListener('click',()=>void openTalkCharacter(item.id));
    }
    list.replaceChildren(fragment);
    controls['sidebar-characters-empty'].hidden=!!snapshot.items.length;
    controls['sidebar-characters-empty'].textContent='No saved companions yet.';
  }
  function setSidebarBusy(){for(const button of sidebarButtons.values())button.disabled=busy||!isFn('activateCharacter');}
  async function openTalkCharacter(id){
    const item=find(id);
    if(!item||busy||!isFn('activateCharacter'))return;
    if(dirty&&!window.confirm('Discard unsaved Soul changes before opening this conversation?'))return;
    sidebarFeedback('');
    if(snapshot.activeId===id){
      if(dirty)fillEditor(find(draftId));
      showPage('talk');
      sidebarButtons.get(id)?.focus?.();
      return;
    }
    busy=true;editorButtons();sidebarFeedback('Opening '+display(item)+'…');
    pauseTalk();
    try{
      acceptSnapshot(await api.activateCharacter({id}));
      if(snapshot.activeId!==id)throw new Error('The selected companion could not be activated.');
      fillEditor(find(id));showPage('talk');sidebarFeedback('');sidebarButtons.get(id)?.focus?.();
    }catch(error){sidebarFeedback(cleanError(error),true);}
    finally{busy=false;editorButtons();}
  }
  function paintCharacters() {
    const list=controls['character-list'];
    const fragment=document.createDocumentFragment();
    for(const item of snapshot.items) {
      const row=document.createElement('li'),button=document.createElement('button');
      button.type='button';
      button.setAttribute('aria-pressed',String(item.id===draftId));
      const picture=document.createElement('span');picture.className='avatar';picture.setAttribute('aria-hidden','true');avatar(picture,item);
      const label=document.createElement('span');label.className='character-label';label.textContent=display(item);
      if(item.id===snapshot.activeId){const note=document.createElement('small');note.textContent='Active';label.append(note);}
      button.append(picture,label);row.append(button);fragment.append(row);
      button.addEventListener('click',()=>chooseEditor(item.id));
    }
    list.replaceChildren(fragment);
    paintSidebar();
    controls['characters-empty'].hidden=snapshot.items.length>0;
    controls['characters-empty'].textContent='No saved companions yet.';
    const current=find(snapshot.activeId);
    controls['talk-character'].textContent=current?display(current):'Your local voice companion';
    if(controls['talk-avatar']) avatar(controls['talk-avatar'],current||{name:'Soulbot'});
  }
  function showCore(view, focus=false) {
    if(!['profile','soul','memory'].includes(view)||view==='memory'&&!find(draftId))return;
    coreView=view;
    controls['character-form'].hidden=view==='memory';
    controls['character-profile-panel'].hidden=view!=='profile';
    controls['character-soul-panel'].hidden=view!=='soul';
    controls['open-profile'].setAttribute('aria-pressed',String(view==='profile'));
    controls['character-editor-title'].textContent=(view==='soul'?'Soul':'Profile')+' · '+(find(draftId)?display(find(draftId)):'New companion');
    controls['character-form'].dataset.coreView=view;
    controls['open-soul'].setAttribute('aria-pressed',String(view==='soul'));
    controls['open-memory'].setAttribute('aria-pressed',String(view==='memory'));
    window.dispatchEvent(new Event('soulbot:character-core-view'));
    if(focus)controls[view==='memory'?'open-memory':'character-editor-title'].scrollIntoView?.({block:'nearest'});
  }
  const soulBytes=value=>Array.from(value.trim()).reduce((count,char)=>{const point=char.codePointAt(0);return count+(point<128?1:point<2048?2:point<65536?3:4);},0);
  function paintSoulBudget(){
    const description=soulBytes(controls['character-soul'].value),pillars=soulBytes(controls['character-pillars'].value);
    controls['soul-description-count'].textContent=description+' / 4,000 UTF-8 bytes';
    controls['soul-pillars-count'].textContent=pillars+' / 1,400 UTF-8 bytes';
    controls['soul-description-count'].dataset.error=String(description>4000);
    controls['soul-pillars-count'].dataset.error=String(pillars>1400);
    controls['soul-limit-note'].hidden=description<=4000&&pillars<=1400;
  }
  function editorButtons() {
    paintSoulBudget();
    const item=find(draftId), saved=!!item;
    setSidebarBusy();
    controls['open-profile'].disabled=busy||!draftReady;
    controls['open-soul'].disabled=busy||!draftReady;
    controls['open-memory'].disabled=busy||!saved;
    controls['import-character'].disabled=busy||!draftReady||!isFn('importCharacter');
    const canExport=saved&&!dirty&&!busy&&isFn('exportCharacter');
    controls['export-profile'].disabled=!canExport;
    controls['export-with-memory'].disabled=!canExport;
    controls['export-character'].setAttribute('aria-disabled',String(!canExport));
    if(!canExport)controls['export-menu'].open=false;
    controls['core-character-name'].textContent=saved?display(item):(controls['character-name'].value.trim()||'New companion');
    controls['core-character-status'].textContent=saved?(dirty?'Unsaved companion changes':item.id===snapshot.activeId?'Active companion':'Saved companion'):'Save this companion to unlock Memory.';
    controls['character-fields'].disabled=busy||!draftReady||!isFn('saveCharacter');
    controls['new-character'].disabled=busy||!draftReady||!isFn('saveCharacter');
    controls['save-character'].disabled=busy||!draftReady||!isFn('saveCharacter');
    controls['activate-character'].disabled=busy||!saved||dirty||item?.id===snapshot.activeId||!isFn('activateCharacter');
    controls['clone-detail-option'].hidden=!controls['character-voice'].value.startsWith('clone-');
    controls['clone-reference-detail'].disabled=busy||!draftReady;
    controls['delete-character'].disabled=busy||!saved||!isFn('deleteCharacter');
    controls['activate-character'].textContent=saved&&item.id===snapshot.activeId?'Active companion':'Set active';
    controls['pick-avatar'].disabled=busy||!saved||!isFn('pickAvatar');
    controls['remove-avatar'].disabled=busy||!item?.avatarDataUrl||!isFn('removeAvatar');
    controls['avatar-note'].textContent=saved ? 'Choose a local PNG or JPEG up to 2 MB.' : 'Save a new companion before choosing an avatar.';
    avatar(controls['avatar-preview'],item||{name:controls['character-name'].value||'New'});
  }
  function installedOptions(kind){
    return [...models.values()].filter(item=>item.kind===kind&&item.status==='installed'&&!engineOnly.has(item.id));
  }
  function retainSavedSelection(options,selected,label){
    // Avoid silently discarding an existing character override when a package
    // is missing or the catalogue is still loading. The disabled placeholder
    // represents ONLY that prior selection, not an available download choice.
    const unavailable=new Option(label,selected);unavailable.disabled=true;options.push(unavailable);
  }
  function selectModels(target,kind,selected) {
    const options=[new Option('Automatic','')];
    const visible=installedOptions(kind);
    for(const item of visible)options.push(new Option(item.title||item.id,item.id));
    if(selected&&!visible.some(item=>item.id===selected))retainSavedSelection(options,selected,'Saved selection unavailable');
    target.replaceChildren(...options);
    target.value=selected||'';
  }
  const baseLanguage=tag=>String(tag||'').trim().toLowerCase().split(/[-_]/)[0];
  function availableLanguages(){
    const recognition=installedOptions('stt'),voices=installedOptions('tts');
    const voiceLanguages=new Set();
    for(const voice of voices){
      const tags=Array.isArray(voice.languages)?voice.languages:[];
      // The private clone's model supports the same explicit languages as Qwen TTS.
      for(const tag of tags.length?tags:/^clone-[a-f0-9]{32}$/.test(voice.id)?qwenCloneLanguages:[])voiceLanguages.add(baseLanguage(tag));
    }
    return languageChoices.filter(([code])=>voiceLanguages.has(code)&&recognition.some(item=>{
      const tags=Array.isArray(item.languages)?item.languages:[];
      // Existing verified Whisper/Qwen ASR packs are multilingual and list
      // no tags; their supported language choice is bounded by the backend.
      return tags.length?tags.some(tag=>baseLanguage(tag)===code):/^(whisper-|qwen3?-asr-)/.test(item.id);
    }));
  }
  function selectLanguages(selected='auto'){
    const target=controls['character-language'],options=[new Option('Automatic — detect the speaker’s language','auto')];
    const available=availableLanguages();
    for(const [code,label] of available)options.push(new Option(label,code));
    if(selected&&selected!=='auto'&&!available.some(([code])=>code===selected)){
      const label=languageChoices.find(([code])=>code===selected)?.[1]||'Current language';
      retainSavedSelection(options,selected,label+' — saved selection');
    }
    target.replaceChildren(...options);target.value=selected||'auto';
  }
  function modelPickers(force=false) {
    const signature=[...models.values()].map(item=>[item.id,item.kind,item.title,item.status==='installed',(item.languages||[]).join(',')].join('|')).join('\n');
    if(!force&&signature===modelSignature)return;
    modelSignature=signature;
    selectModels(controls['character-model'],'llm',controls['character-model'].value);
    selectModels(controls['character-stt'],'stt',controls['character-stt'].value);
    selectModels(controls['character-voice'],'tts',controls['character-voice'].value);
    selectLanguages(controls['character-language'].value||'auto');
  }
  function fillEditor(item) {
    draftId=item?.id||null;
    draftReady=true;dirty=false;
    controls['character-editor-title'].textContent=item?'Soul · '+display(item):'Create a Soul';
    controls['character-name'].value=item?.name||'';
    controls['character-family'].value=item?.familyName||'';
    controls['character-display'].value=item?.displayName||'';
    const soulText=item?.soul||'A friendly, helpful companion.';
    const delimiter='\n\nCore pillars:\n';
    const split=soulText.startsWith('Description:\n')?soulText.indexOf(delimiter):-1;
    controls['character-soul'].value=split>=0?soulText.slice('Description:\n'.length,split):soulText;
    controls['character-pillars'].value=split>=0?soulText.slice(split+delimiter.length):'';
    let previousLanguage='auto';
    try{previousLanguage=localStorage.getItem('soulbot:speech-language')||'auto';}catch{}
    selectLanguages(item?.language||(item?previousLanguage:'auto'));
    controls['character-advanced'].open=Boolean(item?.sttId||item?.voiceId||item?.modelId);
    controls['clone-reference-detail'].checked=Boolean(item?.preferReferenceDetail);
    selectModels(controls['character-model'],'llm',item?.modelId||'');
    selectModels(controls['character-stt'],'stt',item?.sttId||'');
    selectModels(controls['character-voice'],'tts',item?.voiceId||'');
    paintCharacters();editorButtons();
    controls['character-form'].dataset.personaId=draftId||'';
    showCore(item?coreView:'profile');
    window.dispatchEvent(new Event('soulbot:character-editor-changed'));
  }
  function chooseEditor(id) {
    if(busy||id===draftId&&draftReady)return;
    if(dirty&&!window.confirm('Discard the unsaved changes to this companion?'))return;
    feedback('character','');
    fillEditor(find(id));
  }
  function acceptSnapshot(next) {
    if(!next||!Array.isArray(next.items))throw new Error('The desktop host did not return a companion library.');
    const prior=snapshot.activeId;
    const priorProfile=snapshot.items.find(item=>item.id===prior);
    const signature=p=>p?JSON.stringify([p.id,p.name,p.familyName,p.displayName,p.soul,p.modelId,p.sttId,p.voiceId,p.language,p.preferReferenceDetail]):null;
    snapshot={activeId:typeof next.activeId==='string'?next.activeId:null,
      items:next.items.filter(item=>item&&typeof item.id==='string'&&typeof item.name==='string')};
    if(prior&&prior!==snapshot.activeId)pauseTalk();
    // Initial renderer hydration must not interrupt the already-running native
    // warmup; later meaningful active profile edits explicitly invalidate it.
    if(prior&&signature(priorProfile)!==signature(snapshot.items.find(item=>item.id===snapshot.activeId))){
      const change=new Event('soulbot:characters-updated');
      change.activeChanged=prior!==snapshot.activeId;
      window.dispatchEvent(change);
    }
  }
  async function loadCharacters() {
    if(loadingCharacters)return loadingCharacters;
    if(!isFn('characters')) {
      feedback('character','Companion storage is unavailable in this desktop build.',true);
      controls['characters-empty'].textContent='Companion storage unavailable.';
      sidebarFeedback('Companion storage unavailable.',true);
      editorButtons();return;
    }
    if(draftReady)return;
    feedback('character','Loading companion library…');
    loadingCharacters=(async()=>{
      try {
        acceptSnapshot(await api.characters());
        if(!draftReady)fillEditor(find(snapshot.activeId)||snapshot.items[0]);else paintCharacters();
        feedback('character','');
      } catch(error) {
        controls['characters-empty'].textContent='Could not load the saved companions.';
        sidebarFeedback('Could not load companions.',true);
        feedback('character',cleanError(error),true);
      } finally { loadingCharacters=undefined; }
    })();
    return loadingCharacters;
  }
  async function characterAction(method,input,done) {
    if(busy||!isFn(method))return;
    busy=true;editorButtons();feedback('character','Updating companion…');
    try {
      const knownIds=new Set(snapshot.items.map(item=>item.id));
      const next=await api[method](input);
      acceptSnapshot(next);
      if(method==='saveCharacter'||method==='importCharacter') {
        const created=snapshot.items.filter(item=>!knownIds.has(item.id));
        const saved=find(input.id)||(created.length===1?created[0]:created.find(item=>item.name===input.name&&item.soul===input.soul));
        if(!saved)throw new Error('The saved companion was not returned by the host.');
        if(method==='importCharacter')coreView='profile';
        fillEditor(saved);
      } else if(method==='deleteCharacter'){
        if(find(input.id))throw new Error('The companion was not deleted.');
        coreView='profile';
        fillEditor(find(snapshot.activeId)||snapshot.items[0]);
      } else {
        paintCharacters();
      }
      feedback('character',done);
    } catch (error) {
      feedback('character',cleanError(error),true);
    } finally { busy=false;editorButtons(); }
  }

  async function exportSelected(includeMemory) {
    const item=find(draftId);
    if(!item||busy||dirty||!isFn('exportCharacter'))return;
    if(includeMemory&&window.confirm('This export contains your private local Memory, including notes, aliases and facts. Keep the file private and share it only with trusted people. Include Memory?')!==true)return;
    controls['export-menu'].open=false;
    busy=true;editorButtons();feedback('character','Preparing portable companion…');
    try {
      const json=await api.exportCharacter({id:item.id,includeMemory});
      if(typeof json!=='string')throw new Error('The desktop host did not return a companion file.');
      const blob=new Blob([json],{type:'application/json'});
      if(!blob.size||blob.size>4*1024*1024)throw new Error('The companion file exceeded the 4 MiB limit.');
      const url=URL.createObjectURL(blob);
      const anchor=document.createElement('a');
      const safeName=display(item).normalize('NFKD').replace(/[^A-Za-z0-9_-]+/g,'-').replace(/^-+|-+$/g,'').slice(0,64)||'character';
      anchor.download=safeName+'.soulbot.json';anchor.href=url;
      document.body.append(anchor);
      anchor.click();anchor.remove();
      // Allow the WebView time to start the download before releasing the Blob.
      setTimeout(()=>URL.revokeObjectURL(url),30000);
      feedback('character',includeMemory?'Companion exported with private Memory.':'Companion exported without Memory.');
    } catch(error){feedback('character',cleanError(error),true);}
    finally{busy=false;editorButtons();}
  }
  async function importSelectedFile(file) {
    if(!file||busy||!isFn('importCharacter'))return;
    if(!/\.json$/i.test(file.name)||!file.size||file.size>4*1024*1024){
      feedback('character','Choose a nonempty JSON companion file up to 4 MiB.',true);return;
    }
    if(dirty&&!window.confirm('Importing selects the imported companion. Discard the current unsaved Soul changes?'))return;
    busy=true;editorButtons();
    try {
      const json=await file.text();
      if(typeof json!=='string'||new Blob([json]).size>4*1024*1024)throw new Error('The companion file exceeded the 4 MiB limit.');
      // Only inspect the presence of private fields for an explicit choice.
      // The native validator still owns the schema and creates a fresh ID.
      const envelope=JSON.parse(json);
      const hasMemory=(Array.isArray(envelope?.memory)&&envelope.memory.length>0)||
        (Array.isArray(envelope?.ownerMemory?.aliases)&&envelope.ownerMemory.aliases.length>0)||
        (Array.isArray(envelope?.ownerMemory?.facts)&&envelope.ownerMemory.facts.length>0);
      const includeMemory=hasMemory&&window.confirm('This companion file includes private local Memory (notes, aliases or facts). Import that Memory into the new companion? Cancel imports the companion only.')===true;
      busy=false;
      await characterAction('importCharacter',{json,includeMemory},'Companion imported. Its original identity and settings remain separate.');
    } catch(error){feedback('character',cleanError(error),true);}
    finally{busy=false;editorButtons();}
  }
  function bytes(value) {
    if(!Number.isFinite(value)||value<0)return '';
    if(value>=1024**3)return (value/(1024**3)).toFixed(2)+' GiB';
    if(value>=1024**2)return (value/(1024**2)).toFixed(1)+' MiB';
    if(value>=1024)return Math.round(value/1024)+' KiB';
    return Math.round(value)+' B';
  }
  function searchText(value){return String(value??'').toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g,'');}
  function packageMatches(item,query){
    const words=searchText(query).trim().split(/\s+/).filter(Boolean);
    if(!words.length)return true;
    const tags=Array.isArray(item.languages)?item.languages:[];
    const languageNames=tags.flatMap(tag=>languageChoices.find(([code])=>code===baseLanguage(tag))||[]);
    const haystack=searchText([item.id,item.title,item.kind,item.engine,item.status,downloadStates[item.status],item.language,item.license,item.routingPreset,...tags,...languageNames].join(' '));
    return words.every(word=>haystack.includes(word));
  }
  function filterPackages(kind){
    const query=controls['package-search-'+kind]?.value||'';
    let count=0;
    for(const item of models.values()){
      if(item.kind!==kind)continue;
      const visible=packageMatches(item,query);
      const row=modelCards.get(item.id)?.row;
      if(row)row.hidden=!visible;
      if(visible)count++;
    }
    const empty=controls['package-empty-'+kind];
    if(empty){empty.hidden=count!==0;empty.textContent=query.trim()?'No matching packages.':'No packages available.';}
  }
  function setPackageKind(kind){
    if(!packageKinds.includes(kind))return;
    activePackageKind=kind;
    for(const entry of packageKinds){
      const active=entry===kind,tab=controls['package-tab-'+entry],section=controls['package-section-'+entry];
      if(tab){tab.setAttribute('aria-selected',String(active));tab.tabIndex=active?0:-1;}
      if(section)section.hidden=!active;
    }
    filterPackages(kind);
  }
  function paintModel(item) {
    let parts=modelCards.get(item.id);
    if(!parts) {
      const row=document.createElement('li');row.className='card model-card';
      const text=document.createElement('div'), title=document.createElement('h3'), meta=document.createElement('p'), status=document.createElement('p');
      title.className='model-title';meta.className='model-meta';status.className='model-status';
      text.append(title,meta,status);
      const button=document.createElement('button');button.type='button';button.className='button button-secondary';
      button.addEventListener('click',()=>void modelAction(item.id));
      const progress=document.createElement('progress');progress.className='model-progress';progress.hidden=true;
      row.append(text,button,progress);(controls['packages-'+item.kind]||controls['model-list']).append(row);
      parts={row,title,meta,status,button,progress};modelCards.set(item.id,parts);
    }
    const {row,title,meta,status,button,progress}=parts;
    row.dataset.status=item.status;
    title.textContent=item.title||item.id;
    meta.textContent=[
      kindLabels[item.kind]||item.kind, bytes(item.bytes), item.license, item.language,
      Array.isArray(item.languages)?item.languages.join(', '):'', item.preset||item.routingPreset,
    ].filter(x=>typeof x==='string'&&x.trim()).join(' · ');
    const action=modelActions.get(item.id);
    const downloading=item.status==='downloading';
    const determinate=Number.isFinite(item.bytes)&&item.bytes>0&&Number.isFinite(item.receivedBytes);
    const seen=determinate?Math.max(0,Math.min(item.bytes,item.receivedBytes)):null;
    const percent=seen===null?null:Math.floor(100*seen/item.bytes);
    const detail=seen===null?'':bytes(seen)+' of '+bytes(item.bytes)+(percent===100?' · verifying':' · '+percent+'%');
    const info=item.message?String(item.message).slice(0,400):'';
    status.textContent=[action==='cancel'?'Cancellation requested':action==='download'&&!downloading?'Requesting download':downloadStates[item.status]||'Status unavailable',downloading?detail:'',info].filter(Boolean).join(' · ');
    progress.hidden=!downloading;
    if(downloading&&seen!==null){progress.max=item.bytes;progress.value=seen;}else progress.removeAttribute('value');
    progress.setAttribute('aria-label',(item.title||item.id)+' download progress');
    button.textContent=downloading?'Cancel':item.status==='installed'?'Installed':item.status==='external'?'Ollama setup':item.status==='error'?'Retry download':'Download';
    button.disabled=downloading ? !isFn('cancelModel')||action==='cancel' :
      !isFn('downloadModel')||!!action||item.status==='installed'||(item.status==='external'&&item.id!=='ollama-engine')||!Object.hasOwn(downloadStates,item.status);
    controls['models-empty'].hidden=models.size>0;
    filterPackages(item.kind);
  }
  function setModel(item,rev) {
    if(!item||typeof item.id!=='string'||!item.id||!Object.hasOwn(kindLabels,item.kind)||
       !Object.hasOwn(downloadStates,item.status)||rev<(modelRevisions.get(item.id)||0))return;
    modelRevisions.set(item.id,rev);
    models.set(item.id,{...models.get(item.id),...item,message:item.message??''});
    paintModel(models.get(item.id));
    modelPickers();
  }
  async function loadModels(force=false) {
    if(loadingModels)return loadingModels;
    if(!isFn('models')) {
      feedback('models','The package catalog is unavailable in this desktop build.',true);
      controls['models-empty'].textContent='Catalog unavailable.';
      return;
    }
    if(!force&&models.size)return;
    feedback('models','Loading package catalog…');
    const rev=++revisions;
    loadingModels=(async()=>{
      try {
        const result=await api.models();
        if(!Array.isArray(result))throw new Error('The desktop host did not return a package catalog.');
        for(const entry of result)setModel(entry,rev);
        const returned=new Set(result.map(entry=>entry?.id));
        for(const id of models.keys()){
          if(!returned.has(id)&&(modelRevisions.get(id)||0)<=rev){
            modelCards.get(id)?.row.remove?.();modelCards.delete(id);models.delete(id);modelRevisions.delete(id);
          }
        }
        modelPickers();for(const kind of packageKinds)filterPackages(kind);
        controls['models-empty'].hidden=models.size>0;
        if(!models.size)controls['models-empty'].textContent='No packages found.';
        feedback('models','');
      } catch(error) {
        feedback('models',cleanError(error),true);
        if(!models.size) controls['models-empty'].textContent='Could not load the catalog.';
      } finally { loadingModels=undefined; }
    })();
    return loadingModels;
  }
  async function modelAction(id) {
    const item=models.get(id);
    if(!item||item.status==='installed'||(item.status==='external'&&id!=='ollama-engine'))return;
    const downloading=item.status==='downloading';
    if(downloading ? modelActions.get(id)==='cancel'||!isFn('cancelModel') :
       modelActions.has(id)||!isFn('downloadModel'))return;
    const action=downloading?'cancel':'download';
    modelActions.set(id,action);paintModel(item);
    try {
      await api[downloading?'cancelModel':'downloadModel']({id});
      await loadModels(true);
    } catch(error) {
      await loadModels(true);
      feedback('models',cleanError(error),true);
    } finally {
      if(modelActions.get(id)===action)modelActions.delete(id);
      if(models.has(id))paintModel(models.get(id));
    }
  }

  for(const button of nav)button.addEventListener('click',()=>showPage(button.dataset.screen));
  window.addEventListener('soulbot:open-settings',()=>showPage('settings'));
  window.addEventListener('soulbot:open-packages',()=>{setPackageKind('tts');showPage('models');});
  for(const kind of packageKinds){
    controls['package-tab-'+kind]?.addEventListener('click',()=>setPackageKind(kind));
    controls['package-search-'+kind]?.addEventListener('input',()=>filterPackages(kind));
    controls['package-tab-'+kind]?.addEventListener('keydown',event=>{
      const at=packageKinds.indexOf(kind),target=event.key==='ArrowRight'?packageKinds[(at+1)%3]:event.key==='ArrowLeft'?packageKinds[(at+2)%3]:event.key==='Home'?packageKinds[0]:event.key==='End'?packageKinds.at(-1):null;
      if(target){event.preventDefault();setPackageKind(target);controls['package-tab-'+target]?.focus();}
    });
  }
  setPackageKind(activePackageKind);
  window.addEventListener('soulbot:voice-studio-updated',event=>{
    const ids=new Set((event.detail?.voices||[]).map(voice=>voice.id));
    for(const id of models.keys()){
      if(/^clone-[a-f0-9]{32}$/.test(id)&&!ids.has(id)){
        modelCards.get(id)?.row.remove?.();modelCards.delete(id);modelRevisions.delete(id);models.delete(id);
      }
    }
    modelPickers(true);
    void loadModels(true);
  });
  for(const id of fieldIds) controls[id].addEventListener('input',()=>{dirty=true;editorButtons();});
  controls['clone-reference-detail'].addEventListener('change',()=>{dirty=true;editorButtons();});
  controls['new-character'].addEventListener('click',()=>{
    if(!draftId&&draftReady) {
      controls['character-name'].focus();
      return;
    }
    chooseEditor(null);showCore('profile');controls['character-name'].focus();
  });
  controls['open-profile'].addEventListener('click',()=>showCore('profile',true));
  controls['open-soul'].addEventListener('click',()=>showCore('soul',true));
  controls['open-memory'].addEventListener('click',()=>showCore('memory',true));
  controls['export-character'].addEventListener('click',event=>{
    if(controls['export-profile'].disabled)event.preventDefault();
  });
  controls['export-profile'].addEventListener('click',()=>void exportSelected(false));
  controls['export-with-memory'].addEventListener('click',()=>void exportSelected(true));
  controls['import-character'].addEventListener('click',()=>{
    if(controls['import-character'].disabled)return;
    controls['import-character-file'].value='';
    controls['import-character-file'].click();
  });
  controls['import-character-file'].addEventListener('change',()=>{
    const file=controls['import-character-file'].files?.[0];
    controls['import-character-file'].value='';
    void importSelectedFile(file);
  });
  controls['character-form'].addEventListener('submit',event=>{
    event.preventDefault();
    const [name,familyName,displayName,description,modelId,sttId,voiceId,pillars,language]=fieldIds.map(id=>controls[id].value.trim());
    if(!name){showCore('profile');controls['character-name'].focus();feedback('character','Enter a companion name.',true);return;}
    if(!description){showCore('soul');controls['character-soul'].focus();feedback('character','Describe this companion’s Soul before saving.',true);return;}
    const soul=pillars?'Description:\n'+description+'\n\nCore pillars:\n'+pillars:description;
    const unchanged=find(draftId)?.soul===soul;
    if(!unchanged&&(soulBytes(description)>4000||soulBytes(pillars)>1400)){
      showCore('soul');feedback('character','Description: maximum 4,000 UTF-8 bytes. Core pillars: maximum 1,400. Shorten the Soul before saving.',true);return;
    }
    void characterAction('saveCharacter',{...(draftId?{id:draftId}:{}),name,familyName,displayName,soul,
      modelId:modelId||null,sttId:sttId||null,voiceId:voiceId||null,language:language||"auto",preferReferenceDetail:voiceId.startsWith('clone-')&&controls['clone-reference-detail'].checked===true},'Companion saved.');
  });
  controls['activate-character'].addEventListener('click',()=>{
    if(!draftId||dirty)return;
    pauseTalk();
    void characterAction('activateCharacter',{id:draftId},'Active companion updated. Choose Talk when ready.');
  });
  controls['delete-character'].addEventListener('click',()=>{
    const item=find(draftId);
    if(!item||busy||!isFn('deleteCharacter'))return;
    if(snapshot.items.length<2){feedback('character','Create another companion before deleting the last one.',true);return;}
    const name=display(item);
    if(!window.confirm('Delete '+name+' permanently? This removes the companion profile and Soul. Export it first if you want to keep a copy. Existing Memory and History are not erased; clear them separately before deleting if desired. Shared voices and model packages are kept.'))return;
    if(item.id===snapshot.activeId)pauseTalk();
    void characterAction('deleteCharacter',{id:item.id},name+' was deleted.');
  });
  controls['pick-avatar'].addEventListener('click',()=>{
    if(!draftId||busy||!isFn('pickAvatar'))return;
    controls['avatar-file'].value='';
    controls['avatar-file'].click();
  });
  controls['avatar-file'].addEventListener('change',()=>{
    const file=controls['avatar-file'].files?.[0], id=draftId;
    controls['avatar-file'].value='';
    if(!file||!id||busy)return;
    const validMime=file.type==='image/png'||file.type==='image/jpeg'||(!file.type&&/\.(?:png|jpe?g)$/i.test(file.name));
    if(!validMime||!file.size||file.size>2*1024*1024) {
      feedback('character','Choose a PNG or JPEG between 1 byte and 2 MiB.',true);
      return;
    }
    void (async()=>{
      try {
        const data=new Uint8Array(await file.arrayBuffer());
        if(id===draftId&&!busy&&data.byteLength===file.size)
          await characterAction('pickAvatar',{id,bytes:data},'Avatar saved.');
      } catch(error) {
        feedback('character',cleanError(error),true);
      }
    })();
  });
  controls['remove-avatar'].addEventListener('click',()=>{if(draftId)void characterAction('removeAvatar',{id:draftId},'Avatar removed.');});
  controls['refresh-models'].addEventListener('click',()=>void loadModels(true));
  const off = isFn('onModelUpdate') ? api.onModelUpdate(item=>setModel(item,++revisions)) : undefined;
  window.addEventListener('pagehide',()=>{if(typeof off==='function')off();},{once:true});
  editorButtons();
  void loadCharacters();
})();

