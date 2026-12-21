const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const sources=['tauri-bridge.js','memory.js'].map(name=>fs.readFileSync(path.join(__dirname,'..','web',name),'utf8'));
class Element extends EventTarget{
  value='';hidden=false;textContent='';disabled=false;checked=false;children=[];dataset={};
  replaceChildren(...items){this.children=items;}
  append(...items){this.children.push(...items);}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(){
  let current={personaId:'mario',personaName:'Mario',enabled:false,notes:[]};
  const calls=[],elements=new Map(),tab=new Element();
  const byId=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const responses={
    memory_snapshot:()=>current,
    memory_set_consent:body=>current={...current,enabled:body.enabled,notes:body.enabled?current.notes:[]},
    memory_save_note:body=>current={...current,notes:[
      ...current.notes.filter(note=>note.label!==body.label),{label:body.label,summary:body.summary},
    ]},
    memory_forget_note:body=>current={...current,notes:current.notes.filter(note=>note.label!==body.label)},
    capture_begin:()=>12,
  };
  const window=Object.assign(new EventTarget(),{confirm:()=>true,__TAURI__:{
    core:{invoke:async(name,body)=>{calls.push([name,body]);return responses[name]?.(body);}},
    event:{listen:async()=>()=>{}},
  }});
  const sandbox=vm.createContext({window,document:{getElementById:byId,querySelector:()=>tab,createElement:()=>new Element()}});
  sources.forEach(src=>vm.runInContext(src,sandbox));
  await ticks();
  return {calls,byId,window,update(value){current=value;window.dispatchEvent(new Event('soulbot:characters-updated'));}};
}
const clicked=node=>node.dispatchEvent(new Event('click'));
const submit=node=>node.dispatchEvent(new Event('submit',{cancelable:true}));
test('local Memory defaults off, saves and edits only explicit scoped notes, then deletes',async()=>{
  const shell=await build(),el=shell.byId;
  assert.deepEqual(shell.calls.map(call=>call[0]),['memory_snapshot']);
  assert.equal(el('talk-use-memory').disabled,true);
  clicked(el('memory-consent'));await ticks();
  assert.deepEqual(JSON.parse(JSON.stringify(shell.calls.find(call=>call[0]==='memory_set_consent')[1])),{personaId:'mario',enabled:true});
  el('memory-label').value='style';el('memory-summary').value='Prefer brief answers.';submit(el('memory-form'));await ticks();
  const row=el('memory-notes').children[0];
  assert.equal(row.children[1].textContent,'Prefer brief answers.');
  assert.equal(el('talk-use-memory').disabled,false);
  clicked(row.children[2].children[0]);
  assert.equal(el('memory-label').readOnly,true);
  el('memory-summary').value='Prefer detailed answers.';submit(el('memory-form'));await ticks();
  const revised=el('memory-notes').children[0];
  assert.equal(revised.children[1].textContent,'Prefer detailed answers.');
  const saved=shell.calls.filter(call=>call[0]==='memory_save_note');
  assert.deepEqual(JSON.parse(JSON.stringify(saved[1][1])),{personaId:'mario',label:'style',summary:'Prefer detailed answers.'});
  clicked(revised.children[2].children[1]);await ticks();
  assert.equal(el('memory-notes').children.length,0);
  assert.equal(el('talk-use-memory').disabled,true);
});
test('ambient capture does not request Memory, explicit check sets only a boolean; persona changes reset it',async()=>{
  const shell=await build(),el=shell.byId;
  await shell.window.soulbot.armCapture();
  await shell.window.soulbot.armCapture({useMemory:true});
  const payloads=shell.calls.filter(call=>call[0]==='capture_begin').map(call=>JSON.parse(JSON.stringify(call[1])));
  assert.deepEqual(Object.keys(payloads[0]),['nonce']);
  assert.deepEqual(Object.keys(payloads[1]),['nonce','useMemory']);
  assert.equal(payloads[1].useMemory,true);
  el('talk-use-memory').checked=true;
  shell.update({personaId:'rosa',personaName:'Rosa',enabled:true,notes:[{label:'language',summary:'Italian.'}]});
  await ticks();
  assert.equal(el('talk-use-memory').checked,false);
  assert.match(el('memory-persona').textContent,/Rosa/);
  assert.equal(el('memory-notes').children.length,1);
});
