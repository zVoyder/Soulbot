const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const files=['memory.js','person-memory.js'].map(name=>fs.readFileSync(path.join(__dirname,'..','web',name),'utf8'));
class Element extends EventTarget{
  value='';hidden=false;disabled=false;textContent='';children=[];dataset={};attributes={};
  replaceChildren(...items){this.children=items;}
  append(...items){this.children.push(...items);}
  setAttribute(key,val){this.attributes[key]=String(val);}
  focus(){}
  click(){if(!this.disabled)this.dispatchEvent(new Event('click',{cancelable:true}));}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(){
  const elements=new Map(),calls=[],tab=new Element();
  const byId=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const form=byId('character-form');form.dataset.personaId='nova';form.dataset.coreView='memory';
  const facts={nova:[{kind:'communicationStyle',label:'Response style',summary:'Prefer concise replies.',source:'desktopConversation',evidence:'I prefer short answers.',confidence:.9}],souly:[{kind:'project',label:'Game',summary:'Crownfall.',archived:true}]};
  const aliases={nova:[{kind:'preferredName',value:'Denis'}],souly:[{kind:'nickname',value:'Voyder'}]};
  const snapshot=personaId=>({personaId,persons:[{id:'desktop-owner',displayName:aliases[personaId][0]?.value||'You',aliases:aliases[personaId].slice(),facts:facts[personaId].slice()}]});
  const legacy=personaId=>({personaId,personaName:personaId==='nova'?'Nova':'Souly',enabled:true,notes:[]});
  const window=Object.assign(new EventTarget(),{confirm:()=>true});
  window.soulbot={
    memorySnapshot:async({personaId}={})=>legacy(personaId||'souly'),
    memoryClear:async({personaId})=>{calls.push(['clear',personaId]);facts[personaId]=[];aliases[personaId]=[];return legacy(personaId);},
    personMemorySnapshot:async({personaId})=>{calls.push(['snapshot',personaId]);return snapshot(personaId);},
    personAliasSave:async({personaId,kind,value})=>{calls.push(['save',personaId,kind,value]);aliases[personaId].push({kind,value});return snapshot(personaId);},
    personAliasForget:async({personaId,kind,value})=>{calls.push(['forgetAlias',personaId,kind,value]);aliases[personaId]=aliases[personaId].filter(a=>a.kind!==kind||a.value!==value);return snapshot(personaId);},
    personFactForget:async({personaId,kind,label})=>{calls.push(['forgetFact',personaId,kind,label]);facts[personaId]=facts[personaId].filter(f=>f.kind!==kind||f.label!==label);return snapshot(personaId);},
  };
  const doc={getElementById:byId,querySelector:()=>tab,createElement:()=>new Element()};
  for(const source of files)vm.runInNewContext(source,{window,document:doc,Event,CustomEvent});
  await ticks();await ticks();
  return {byId,window,calls,choose(id){form.dataset.personaId=id;window.dispatchEvent(new Event('soulbot:character-editor-changed'));}};
}
test('selected person reveals aliases and learned facts; exact camelCase actions remain scoped to selected character',async()=>{
  const shell=await build(),el=shell.byId;
  assert.equal(el('person-memory').hidden,false);
  assert.equal(el('person-display-name').textContent,'Denis');
  assert.equal(el('person-alias-list').children[0].children[0].textContent,'Preferred name: Denis');
  const fact=el('person-fact-list').children[0];
  assert.equal(fact.children[1].textContent,'Prefer concise replies.');
  assert.equal(fact.children[3].children[1].textContent,'I prefer short answers.');
  shell.window.confirm=()=>false;
  fact.children[0].children[1].click();await ticks();
  assert.ok(!shell.calls.some(([op])=>op==='forgetFact'));
  shell.window.confirm=()=>true;
  fact.children[0].children[1].click();await ticks();
  assert.ok(shell.calls.some(([op,id,kind,label])=>op==='forgetFact'&&id==='nova'&&kind==='communicationStyle'&&label==='Response style'));
  assert.equal(el('person-fact-list').children.length,0);
  el('person-alias-kind').value='displayName';el('person-alias-value').value='Denis Faraci';
  el('person-alias-form').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.ok(shell.calls.some(([op,id,kind,value])=>op==='save'&&id==='nova'&&kind==='displayName'&&value==='Denis Faraci'));
  el('person-alias-list').children[1].children[1].click();await ticks();
  assert.ok(shell.calls.some(([op,id,kind,value])=>op==='forgetAlias'&&id==='nova'&&kind==='displayName'&&value==='Denis Faraci'));
  shell.choose('souly');await ticks();
  assert.equal(el('person-display-name').textContent,'Voyder');
  assert.equal(el('person-fact-list').children[0].children[1].textContent,'Crownfall.');
  fact.children[0].children[1].click();await ticks(); // stale DOM action
  assert.equal(shell.calls.filter(([op])=>op==='forgetFact').length,1);
});
test('Clear Memory includes aliases and learned facts; manual empty list does not disable populated person memory clear',async()=>{
  const shell=await build(),el=shell.byId;
  assert.equal(el('memory-notes').children.length,0);
  assert.equal(el('memory-clear').disabled,false);
  let prompt;
  shell.window.confirm=text=>{prompt=text;return true;};
  el('memory-clear').click();await ticks();await ticks();
  assert.match(prompt,/aliases and learned facts/);
  assert.ok(shell.calls.some(([op,id])=>op==='clear'&&id==='nova'));
  assert.equal(el('person-fact-list').children.length,0);
  assert.equal(el('person-alias-list').children.length,0);
  assert.equal(el('memory-clear').disabled,true);
  shell.choose('souly');await ticks();
  assert.equal(el('person-fact-list').children.length,1);
});

test('archived person facts are labeled and forgetting is scoped to the selected person profile',async()=>{
  const shell=await build(),el=shell.byId;
  assert.match(el('person-fact-list').children[0].children[0].children[0].children[0].textContent,/^Active/);
  shell.choose('souly');await ticks();const row=el('person-fact-list').children[0];
  assert.match(row.children[0].children[0].children[0].textContent,/^Secondary archive/);
  row.children[0].children[1].click();await ticks();assert.ok(shell.calls.some(([op,id,kind,label])=>op==='forgetFact'&&id==='souly'&&kind==='project'&&label==='Game'));
  assert.equal(el('person-fact-list').children.length,0);shell.choose('nova');await ticks();assert.equal(el('person-fact-list').children.length,1);
});