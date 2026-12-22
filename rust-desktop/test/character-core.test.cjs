const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const sources=['library.js','memory.js'].map(name=>fs.readFileSync(path.join(__dirname,'..','web',name),'utf8'));
class Element extends EventTarget {
  value='';hidden=false;textContent='';disabled=false;children=[];dataset={};attrs={};open=false;
  replaceChildren(...items){this.children=items;}
  append(...items){this.children.push(...items);}
  setAttribute(key,val){this.attrs[key]=String(val);}
  removeAttribute(key){delete this.attrs[key];}
  focus(){this.focused=true;}
  scrollIntoView(){}
  click(){if(!this.disabled)this.dispatchEvent(new Event('click',{cancelable:true}));}
  remove(){}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(){
  const elements=new Map(),calls=[],downloads=[],blobs=[];
  const byId=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const nav=['talk','characters','models','history','discord'].map(screen=>Object.assign(new Element(),{dataset:{screen}}));
  const profiles=[{id:'souly',name:'Souly',soul:'Friendly, neutral companion.'},{id:'nova',name:'Nova',soul:'Curious explorer.'}];
  const notes={souly:[{label:'style',summary:'Prefer concise replies.'}],nova:[{label:'language',summary:'Italian conversation.'}]};
  const body=new Element();
  const window=Object.assign(new EventTarget(),{confirm:()=>true});
  let activeId='souly';
  const snapshot=()=>({activeId,items:profiles.slice()});
  window.soulbot={
    characters:async()=>snapshot(),
    deleteCharacter:async({id})=>{
      calls.push(['delete',id]);
      const index=profiles.findIndex(p=>p.id===id);
      if(index<0||profiles.length<2)throw new Error('Cannot delete');
      profiles.splice(index,1);
      if(activeId===id)activeId=profiles[Math.min(index,profiles.length-1)].id;
      return snapshot();
    },
    models:async()=>[],
    memorySnapshot:async({personaId}={})=>{
      calls.push(['memorySnapshot',personaId]);const id=personaId||'souly';
      return {personaId:id,personaName:profiles.find(p=>p.id===id).name,enabled:true,notes:notes[id]||[]};
    },
    memoryClear:async({personaId})=>{calls.push(['clear',personaId]);notes[personaId]=[];return window.soulbot.memorySnapshot({personaId});},
    exportCharacter:async({id,includeMemory})=>{calls.push(['export',id,includeMemory]);return JSON.stringify({name:profiles.find(x=>x.id===id).name,...(includeMemory?{notes:notes[id]}:{})});},
    importCharacter:async({json,includeMemory})=>{calls.push(['import',json,includeMemory]);const data=JSON.parse(json);profiles.push({id:'imported',name:data.name,soul:'Imported core.'});return snapshot();},
    saveCharacter:async(input)=>{calls.push(['saveCharacter',input]);const p=profiles.find(x=>x.id===input.id);if(p)Object.assign(p,input);return snapshot();},activateCharacter:async()=>snapshot(),
  };
  const document={
    body, getElementById:byId,
    querySelectorAll:()=>nav,querySelector:()=>nav[1],
    createDocumentFragment:()=>new Element(),
    createElement:tag=>{
      const el=new Element();
      if(tag==='a')el.click=()=>downloads.push({name:el.download,blob:blobs.at(-1)});
      return el;
    },
  };
  vm.runInNewContext(sources[0],{window,document,Event,Option:class{constructor(label,value){this.label=label;this.value=value;}},Blob,Uint8Array,URL:{createObjectURL:blob=>{blobs.push(blob);return 'blob:fixture';},revokeObjectURL(){}},setTimeout:()=>0});
  vm.runInNewContext(sources[1],{window,document,Event});
  await ticks();await ticks();
  return {byId,window,nav,calls,downloads,choose(index){
    byId('character-list').children[0].children[index].children[0].click();
  }};
}
test('Soul and Memory portals load the selected inactive persona, not the active owner',async()=>{
  const shell=await build(),el=shell.byId;
  shell.nav[1].click();
  assert.equal(el('core-character-name').textContent,'Souly');
  assert.equal(el('character-form').hidden,false);assert.equal(el('desktop-memory-panel').hidden,true);
  shell.choose(1);await ticks();
  assert.equal(el('character-soul').value,'Curious explorer.');
  el('open-memory').click();await ticks();
  assert.equal(el('open-memory').attrs['aria-pressed'],'true');
  assert.equal(el('character-form').hidden,true);assert.equal(el('desktop-memory-panel').hidden,false);
  assert.equal(el('memory-notes').children[0].children[1].textContent,'Italian conversation.');
  assert.ok(shell.calls.some(([cmd,id])=>cmd==='memorySnapshot'&&id==='nova'));
  el('memory-clear').click();await ticks();
  assert.ok(shell.calls.some(([cmd,id])=>cmd==='clear'&&id==='nova'));
  shell.choose(0);await ticks();
  assert.equal(el('memory-notes').children[0].children[1].textContent,'Prefer concise replies.');
  el('open-soul').click();assert.equal(el('desktop-memory-panel').hidden,true);
  assert.equal(el('character-form').hidden,false);
});
test('portable export excludes Memory by default and requires explicit approval for private notes; safe import selects new profile',async()=>{
  const shell=await build(),el=shell.byId;
  shell.choose(1);await ticks();
  el('export-profile').click();await ticks();
  assert.equal(shell.downloads[0].name,'Nova.soulbot.json');
  assert.deepEqual(JSON.parse(await shell.downloads[0].blob.text()),{name:'Nova'});
  shell.window.confirm=()=>false;
  el('export-with-memory').click();await ticks();
  assert.equal(shell.calls.filter(([cmd,id,include])=>cmd==='export'&&include).length,0);
  shell.window.confirm=()=>true;
  el('export-with-memory').click();await ticks();
  assert.equal(JSON.parse(await shell.downloads[1].blob.text()).notes[0].summary,'Italian conversation.');
  el('import-character-file').files=[{name:'large.json',size:4*1024*1024+1,text:async()=>'{ }'}];
  el('import-character-file').dispatchEvent(new Event('change'));await ticks();
  assert.equal(shell.calls.some(([cmd])=>cmd==='import'),false);
  el('import-character-file').files=[{name:'friend.soulbot.json',size:17,text:async()=>'{"name":"Friend"}'}];
  el('import-character-file').dispatchEvent(new Event('change'));await ticks();await ticks();
  assert.equal(el('core-character-name').textContent,'Friend');
  assert.equal(el('character-soul').value,'Imported core.');
  assert.equal(el('talk-character').textContent,'Souly');
  assert.equal(el('open-profile').attrs['aria-pressed'],'true');
});

test('structured or legacy Memory import requires explicit confirmation; denial still imports profile only',async()=>{
  for(const approve of [true,false]){
    for(const owner of [{ownerMemory:{aliases:[{kind:'preferredName',value:'Denis'}],facts:[]}},{memory:[{label:'style',summary:'Short replies'}]}]){
      const shell=await build(),el=shell.byId;
      const prompts=[];
      shell.window.confirm=message=>{prompts.push(message);return approve;};
      const json=JSON.stringify({name:'Imported',...owner});
      el('import-character-file').files=[{name:'owner.soulbot.json',size:new Blob([json]).size,text:async()=>json}];
      el('import-character-file').dispatchEvent(new Event('change'));await ticks();await ticks();
      assert.equal(prompts.length,1);
      assert.match(prompts[0],/private local Memory/);
      assert.deepEqual(shell.calls.find(([cmd])=>cmd==='import'),['import',json,approve]);
      assert.equal(el('core-character-name').textContent,'Imported');
      assert.equal(el('talk-character').textContent,'Souly');
    }
  }
});


test('Profile and Soul are distinct views; description and pillars save together without altering model settings',async()=>{
  const shell=await build(),el=shell.byId;
  shell.nav[1].click();
  assert.equal(el('character-profile-panel').hidden,false);
  assert.equal(el('character-soul-panel').hidden,true);
  el('character-model').value='model-a';
  el('open-soul').click();
  assert.equal(el('character-profile-panel').hidden,true);
  assert.equal(el('character-soul-panel').hidden,false);
  el('character-soul').value='A calm companion.';
  el('character-pillars').value='Respect privacy.\nBe curious.';
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await ticks();await ticks();
  const saved=shell.calls.find(([cmd])=>cmd==='saveCharacter')[1];
  assert.equal(saved.soul,'Description:\nA calm companion.\n\nCore pillars:\nRespect privacy.\nBe curious.');
  assert.equal(saved.modelId,'model-a');
  el('open-profile').click();
  assert.equal(el('character-soul-panel').hidden,true);
  assert.equal(el('character-profile-panel').hidden,false);
  assert.equal(el('character-model').value,'model-a');
  el('open-soul').click();
  assert.equal(el('character-soul').value,'A calm companion.');
  assert.equal(el('character-pillars').value,'Respect privacy.\nBe curious.');
});

test('character language persists independently with optional advanced overrides',async()=>{
  const shell=await build(),el=shell.byId;
  shell.nav[1].click();
  assert.equal(el('character-language').value,'auto');
  assert.equal(el('character-advanced').open,false);
  el('character-language').value='it';
  el('character-language').dispatchEvent(new Event('input'));
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await ticks();await ticks();
  let saved=shell.calls.filter(([cmd])=>cmd==='saveCharacter').at(-1)[1];
  assert.equal(saved.language,'it');
  assert.equal(saved.sttId,null);
  assert.equal(saved.voiceId,null);
  shell.choose(1);await ticks();
  assert.equal(el('character-language').value,'auto');
  shell.choose(0);await ticks();
  assert.equal(el('character-language').value,'it');
  el('character-stt').value='whisper-large-v3-turbo-q5';
  el('character-voice').value='piper-it-paola-medium';
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await ticks();await ticks();
  saved=shell.calls.filter(([cmd])=>cmd==='saveCharacter').at(-1)[1];
  assert.equal(saved.language,'it');
  assert.equal(saved.sttId,'whisper-large-v3-turbo-q5');
  assert.equal(saved.voiceId,'piper-it-paola-medium');
  assert.equal(el('character-advanced').open,true);
});

test('Delete requires confirmation and only removes the selected profile, with correct next active companion',async()=>{
  const shell=await build(),el=shell.byId;
  shell.nav[1].click();shell.choose(1);
  shell.window.confirm=()=>false;
  el('delete-character').click();await ticks();
  assert.equal(shell.calls.some(([cmd])=>cmd==='delete'),false);
  shell.window.confirm=()=>true;
  el('delete-character').click();await ticks();await ticks();
  assert.deepEqual(shell.calls.find(([cmd])=>cmd==='delete'),['delete','nova']);
  assert.equal(el('core-character-name').textContent,'Souly');
  assert.equal(el('sidebar-character-list').children[0].children.length,1);
  el('delete-character').click();await ticks();
  assert.equal(shell.calls.filter(([cmd])=>cmd==='delete').length,1);
  assert.match(el('character-feedback').textContent,/last one/);
  const second=await build(),e=second.byId;
  second.nav[1].click();
  e('delete-character').click();await ticks();await ticks();
  assert.equal(e('talk-character').textContent,'Nova');
  assert.equal(e('core-character-name').textContent,'Nova');
});

test('Clone reference detail preference is only offered on a cloned voice and saved locally',async()=>{
  const shell=await build(),el=shell.byId;
  assert.equal(el('clone-detail-option').hidden,true);
  el('character-voice').value='clone-demo';
  el('character-voice').dispatchEvent(new Event('input'));
  assert.equal(el('clone-detail-option').hidden,false);
  el('clone-reference-detail').checked=true;
  el('clone-reference-detail').dispatchEvent(new Event('change'));
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await ticks();await ticks();
  assert.equal(shell.calls.find(([cmd])=>cmd==='saveCharacter')[1].preferReferenceDetail,true);
});

test('Soul limits count UTF-8 bytes separately and reject excessive new text without changing existing data',async()=>{
  const shell=await build(),el=shell.byId;
  el('open-soul').click();
  el('character-soul').value='à'.repeat(2001);
  el('character-soul').dispatchEvent(new Event('input'));
  assert.equal(el('soul-description-count').textContent,'4002 / 4,000 UTF-8 bytes');
  assert.equal(el('soul-description-count').dataset.error,'true');
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await ticks();
  assert.equal(shell.calls.some(([cmd])=>cmd==='saveCharacter'),false);
  el('character-soul').value='Companion description.';
  el('character-pillars').value='A'.repeat(1401);
  el('character-pillars').dispatchEvent(new Event('input'));
  assert.equal(el('soul-pillars-count').dataset.error,'true');
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.equal(shell.calls.some(([cmd])=>cmd==='saveCharacter'),false);
  el('character-pillars').value='Be honest.';
  el('character-pillars').dispatchEvent(new Event('input'));
  el('character-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.equal(shell.calls.filter(([cmd])=>cmd==='saveCharacter').length,1);
});
