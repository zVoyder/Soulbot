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
  let current={personaId:'mario',personaName:'Mario',enabled:true,notes:[]};
  const calls=[],elements=new Map(),tab=new Element();
  const byId=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const responses={
    memory_snapshot:()=>current,
    memory_set_consent:body=>current={...current,enabled:body.enabled,notes:body.enabled?current.notes:[]},
    memory_link_discord:body=>current={...current,linkedDiscord:body.linked?"91":null,linkedContext:body.linked?"Discord source: Project Comet":null},
    memory_save_note:body=>current={...current,notes:[
      ...current.notes.filter(note=>note.label!==body.label),{label:body.label,summary:body.summary},
    ]},
    memory_clear:body=>current={...current,notes:[]},
    memory_forget_note:body=>current={...current,notes:current.notes.filter(note=>note.label!==body.label)},
    memory_forget_conversation:body=>current={...current,conversations:current.conversations.filter(row=>row.session!==body.session)},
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
test('local Memory defaults on, saves and edits scoped notes, and can clear only that character',async()=>{
  const shell=await build(),el=shell.byId;
  assert.deepEqual(shell.calls.map(call=>call[0]),['memory_snapshot']);
  assert.equal(el('memory-clear').disabled,true);
  assert.equal(el('memory-save').disabled,false);
  el('memory-label').value='style';el('memory-summary').value='Prefer brief answers.';submit(el('memory-form'));await ticks();
  const row=el('memory-notes').children[0];
  assert.equal(row.children[1].textContent,'Prefer brief answers.');
  assert.equal(el('memory-clear').disabled,false);
  clicked(row.children[2].children[0]);
  assert.equal(el('memory-label').readOnly,true);
  el('memory-summary').value='Prefer detailed answers.';submit(el('memory-form'));await ticks();
  const revised=el('memory-notes').children[0];
  assert.equal(revised.children[1].textContent,'Prefer detailed answers.');
  const saved=shell.calls.filter(call=>call[0]==='memory_save_note');
  assert.deepEqual(JSON.parse(JSON.stringify(saved[1][1])),{personaId:'mario',label:'style',summary:'Prefer detailed answers.'});
  shell.window.confirm=()=>false;
  clicked(el('memory-clear'));await ticks();
  assert.equal(el('memory-notes').children.length,1);
  shell.window.confirm=()=>true;
  clicked(el('memory-clear'));await ticks();
  const clear=shell.calls.find(call=>call[0]==='memory_clear');
  assert.deepEqual(JSON.parse(JSON.stringify(clear[1])),{personaId:'mario'});
  assert.equal(el('memory-notes').children.length,0);
  assert.equal(el('memory-clear').disabled,true);
});
test('capture has no per-session Memory payload; character changes load only that profile',async()=>{
  const shell=await build(),el=shell.byId;
  await shell.window.soulbot.armCapture();
  await shell.window.soulbot.armCapture({useMemory:true});
  const payloads=shell.calls.filter(call=>call[0]==='capture_begin').map(call=>JSON.parse(JSON.stringify(call[1])));
  assert.deepEqual(Object.keys(payloads[0]),['nonce']);
  assert.deepEqual(Object.keys(payloads[1]),['nonce']);
  shell.update({personaId:'rosa',personaName:'Rosa',enabled:true,notes:[{label:'language',summary:'Italian.'}]});
  await ticks();
  assert.match(el('memory-persona').textContent,/Rosa/);
  assert.equal(el('memory-notes').children.length,1);
});

test('conversation summaries appear separately and delete without touching manual notes',async()=>{
  const shell=await build(),el=shell.byId;
  shell.update({personaId:'mario',personaName:'Mario',enabled:true,notes:[{label:'manual',summary:'Keep this'}],conversations:[{session:'call-1',summary:'We discussed Starforge',covered:12,semantic:false}]});
  await ticks();const list=el('memory-notes').children;
  assert.equal(list.length,3);assert.equal(list[1].children[0].textContent,'Primary conversation summaries');
  assert.equal(list[2].children[1].textContent,'We discussed Starforge');
  assert.equal(list[2].children[3].children.length,1);
  shell.window.confirm=()=>false;clicked(list[2].children[3].children[0]);await ticks();assert.equal(shell.calls.filter(c=>c[0]==='memory_forget_conversation').length,0);
  shell.window.confirm=()=>true;clicked(list[2].children[3].children[0]);await ticks();
  assert.deepEqual(JSON.parse(JSON.stringify(shell.calls.find(c=>c[0]==='memory_forget_conversation')[1])),{personaId:'mario',session:'call-1'});
  assert.equal(el('memory-notes').children.length,1);assert.equal(el('memory-notes').children[0].children[1].textContent,'Keep this');
});
test('secondary archive is separately labeled with range, call count and grouped deletion',async()=>{
  const shell=await build(),el=shell.byId;
  shell.update({personaId:'mario',personaName:'Mario',enabled:true,notes:[{label:'manual',summary:'Retain manual'}],conversations:[{session:'call-2',summary:'Detailed recent call',covered:8,semantic:true,archiveLevel:0,sessions:1},{session:'archive-1',summary:'Compressed older topics',covered:44,archiveLevel:2,sessions:7,firstAt:1500000000,lastAt:1500008000}]});
  await ticks();const list=el('memory-notes').children;
  assert.equal(list[1].children[0].textContent,'Primary conversation summaries');
  assert.equal(list[3].children[0].textContent,'Secondary archive');
  assert.match(list[4].children[0].textContent,/Grouped conversations/);assert.match(list[4].children[2].textContent,/level 2.*7 calls.*44 messages/);
  shell.window.confirm=()=>true;clicked(list[4].children[3].children[0]);await ticks();
  assert.equal(shell.calls.find(c=>c[0]==='memory_forget_conversation')[1].session,'archive-1');
  assert.equal(el('memory-notes').children.length,3);assert.equal(el('memory-notes').children[0].children[1].textContent,'Retain manual');
});
test('three Memory documents open only on explicit click, scoped to selected character',async()=>{
  const shell=await build(),el=shell.byId;
  assert.equal(shell.calls.filter(c=>c[0]==='memory_open_view').length,0);
  for(const section of ['primary','secondary','people']){
    assert.equal(el('memory-open-'+section).disabled,false);
    clicked(el('memory-open-'+section));await ticks();
  }
  assert.deepEqual(shell.calls.filter(c=>c[0]==='memory_open_view').map(c=>JSON.parse(JSON.stringify(c[1]))),[
    {personaId:'mario',section:'primary'},{personaId:'mario',section:'secondary'},{personaId:'mario',section:'people'}]);
  shell.update({personaId:'rosa',personaName:'Rosa',enabled:false,notes:[]});await ticks();
  assert.equal(el('memory-open-primary').disabled,true);
  clicked(el('memory-open-primary'));await ticks();
  assert.equal(shell.calls.filter(c=>c[0]==='memory_open_view').length,3);
});

test('production Memory has three Markdown buttons and only compact privacy controls, no legacy editor or eager fetch',async()=>{
  const html=fs.readFileSync(path.join(__dirname,'..','web','index.html'),'utf8');
  assert.doesNotMatch(html,/id="(?:memory-manage|memory-form|person-alias-form|memory-notes)"/);
  const elements=new Map(),calls=[];
  for(const name of ['desktop-memory-panel','memory-consent','memory-clear','memory-feedback','memory-persona','memory-open-primary','memory-open-secondary','memory-open-people','character-form','memory-inactive'])elements.set(name,new Element());
  const byId=id=>elements.get(id)||null,editor=byId('character-form');
  editor.dataset={personaId:'mario',coreView:'profile'};
  const snapshot={personaId:'mario',personaName:'Mario',enabled:true,notes:[],conversations:[]};
  const window=Object.assign(new EventTarget(),{confirm:()=>true,soulbot:{memorySnapshot:async({personaId})=>{calls.push(['snapshot',personaId]);return snapshot;},memoryOpenView:async(data)=>calls.push(['open',JSON.parse(JSON.stringify(data))]),memoryClear:async(data)=>{calls.push(['clear',JSON.parse(JSON.stringify(data))]);return snapshot;}}});
  vm.runInNewContext(sources[1],{window,document:{getElementById:byId,querySelector:()=>null},Event});
  await ticks();assert.deepEqual(calls,[]);assert.equal(byId('desktop-memory-panel').hidden,true);
  editor.dataset.coreView='memory';window.dispatchEvent(new Event('soulbot:character-core-view'));await ticks();
  assert.equal(byId('desktop-memory-panel').hidden,false);assert.equal(byId('memory-clear').disabled,false);
  for(const section of ['primary','secondary','people']){clicked(byId('memory-open-'+section));await ticks();}
  assert.deepEqual(calls.filter(c=>c[0]==='open').map(c=>c[1].section),['primary','secondary','people']);
  clicked(byId('memory-clear'));await ticks();assert.ok(calls.some(c=>c[0]==='clear'&&c[1].personaId==='mario'));
});

test('linked Discord memory requires local confirmation and never sends an account or token from renderer',async()=>{
  const shell=await build(),el=shell.byId;
  shell.update({personaId:'mario',personaName:'Mario',enabled:true,notes:[],linkedDiscord:null,linkedContext:null});
  await ticks();
  const panel=el('desktop-memory-panel');
  const link=panel.children.find(child=>child.textContent==='Link my Discord memory');
  assert.ok(link);
  shell.window.confirm=()=>false;clicked(link);await ticks();
  assert.equal(shell.calls.filter(c=>c[0]==='memory_link_discord').length,0);
  shell.window.confirm=()=>true;clicked(link);await ticks();
  const payload=shell.calls.find(c=>c[0]==='memory_link_discord')[1];
  assert.deepEqual(JSON.parse(JSON.stringify(payload)),{personaId:'mario',linked:true});
  assert.equal(link.textContent,'Unlink Discord memory');
  const review=panel.children.find(child=>child.children.some(c=>c.textContent==='Review linked Discord recall'));
  assert.ok(review.children.some(c=>c.textContent.includes('Discord source')));
  clicked(link);await ticks();
  assert.equal(link.textContent,'Link my Discord memory');
  assert.equal(review.hidden,true);
});
