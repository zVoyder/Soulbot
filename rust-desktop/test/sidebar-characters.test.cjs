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
async function build(animated=false,reduced=false){
  const elements=new Map(),calls=[],downloads=[],blobs=[],animations=[];
  const byId=id=>{
    if(!elements.has(id)){
      const node=new Element();
      node.classList={add(){},remove(){}};
      if(animated&&id.startsWith('screen-'))node.animate=(frames,options)=>{
        let resolve,reject;const finished=new Promise((yes,no)=>{resolve=yes;reject=no;});
        const animation={id,frames,options,finished,resolve,cancel(){reject(Error('cancelled'));}};
        animations.push(animation);return animation;
      };
      elements.set(id,node);
    }
    return elements.get(id);
  };
  const nav=['talk','characters','models','history','discord'].map(screen=>Object.assign(new Element(),{dataset:{screen}}));
  const profiles=[{id:'souly',name:'Souly',soul:'Friendly, neutral companion.'},{id:'nova',name:'Nova',soul:'Curious explorer.'}];
  const notes={souly:[{label:'style',summary:'Prefer concise replies.'}],nova:[{label:'language',summary:'Italian conversation.'}]};
  const body=new Element();
  const window=Object.assign(new EventTarget(),{confirm:()=>true,matchMedia:()=>({matches:reduced})});
  window.addEventListener('soulbot:pause-talk',()=>calls.push(['pauseTalk']));
  let activeId='souly';
  const snapshot=()=>({activeId,items:profiles.slice()});
  window.soulbot={
    characters:async()=>snapshot(),
    models:async()=>[],
    memorySnapshot:async({personaId}={})=>{
      calls.push(['memorySnapshot',personaId]);const id=personaId||'souly';
      return {personaId:id,personaName:profiles.find(p=>p.id===id).name,enabled:true,notes:notes[id]||[]};
    },
    memoryClear:async({personaId})=>{calls.push(['clear',personaId]);notes[personaId]=[];return window.soulbot.memorySnapshot({personaId});},
    exportCharacter:async({id,includeMemory})=>{calls.push(['export',id,includeMemory]);return JSON.stringify({name:profiles.find(x=>x.id===id).name,...(includeMemory?{notes:notes[id]}:{})});},
    importCharacter:async({json})=>{calls.push(['import',json]);const data=JSON.parse(json);profiles.push({id:'imported',name:data.name,soul:'Imported core.'});return snapshot();},
    saveCharacter:async()=>snapshot(),activateCharacter:async({id})=>{calls.push(['activate',id]);activeId=id;return snapshot();},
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
  return {byId,window,nav,calls,downloads,animations,sidebar(index){byId('sidebar-character-list').children[0].children[index].children[0].click();},choose(index){
    byId('character-list').children[0].children[index].children[0].click();
  }};
}
test('sidebar activates selected companion, preserves unsaved drafts until confirmed, and never starts microphone',async()=>{
  const shell=await build(),el=shell.byId;
  shell.nav[1].click();
  el('character-soul').value='Unsaved';el('character-soul').dispatchEvent(new Event('input'));
  shell.window.confirm=()=>false;
  shell.sidebar(1);await ticks();
  assert.ok(!shell.calls.some(([op])=>op==='activate'));
  assert.equal(el('character-soul').value,'Unsaved');
  shell.window.confirm=()=>true;
  shell.sidebar(1);await ticks();await ticks();
  assert.ok(shell.calls.some(([op,id])=>op==='activate'&&id==='nova'));
  assert.equal(el('talk-character').textContent,'Nova');
  assert.equal(el('screen-talk').hidden,false);
  assert.equal(el('screen-characters').hidden,true);
  const selected=el('sidebar-character-list').children[0].children[1].children[0];
  assert.equal(selected.attrs['aria-pressed'],'true');
  shell.nav[2].click();shell.sidebar(1);await ticks();
  assert.equal(el('screen-talk').hidden,false);
  assert.equal(shell.calls.filter(([op])=>op==='activate').length,1);
  assert.ok(shell.calls.some(([op])=>op==='pauseTalk'));
});
test('category transition makes old page inert immediately and never hides newest destination on rapid switching',async()=>{
  const shell=await build(true),el=shell.byId;
  shell.nav[1].click();
  assert.equal(el('screen-talk').inert,true);
  assert.equal(el('screen-talk').attrs['aria-hidden'],'true');
  assert.equal(el('screen-characters').hidden,false);
  assert.ok(shell.calls.some(([op])=>op==='pauseTalk'));
  const first=shell.animations.slice();
  shell.nav[2].click();shell.nav[1].click();
  assert.equal(el('screen-characters').hidden,false);
  assert.equal(el('screen-characters').inert,false);
  first.forEach(a=>a.resolve());
  shell.animations.forEach(a=>a.resolve());await ticks();
  assert.equal(el('screen-characters').hidden,false);
  assert.equal(el('screen-models').hidden,true);
  assert.equal(el('screen-talk').hidden,true);
  assert.ok(shell.animations.some(a=>a.options.duration===150));
  const reduced=await build(true,true);
  reduced.nav[1].click();
  assert.equal(reduced.animations.length,0);
  assert.equal(reduced.byId('screen-talk').hidden,true);
});
