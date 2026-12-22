const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const src=fs.readFileSync(path.join(__dirname,'..','web','cloud-settings.js'),'utf8');
class Element extends EventTarget{
  constructor(tag='div'){super();this.tagName=tag;this.children=[];this.value='';this.checked=false;this.hidden=true;this.textContent='';this.checked=false;}
  append(...items){this.children.push(...items);}
  replaceChildren(...items){this.children=items;}
}
function fixture(){
  const nodes=new Map(),listener=new Map(),navigation=[],invocations=[];
  const settings={cloudAutomatic:false,freeOnly:true,providers:[{provider:'groq',enabled:false,priority:1,model:'openai/gpt-oss-120b',accountOrEndpoint:'',freeAccountConfirmed:false,allowPaid:false}]};
  const get=id=>{if(!nodes.has(id))nodes.set(id,new Element());return nodes.get(id)};
  const document={getElementById:get,createElement:tag=>new Element(tag)};
  const location={get href(){return 'https://tauri.localhost/index.html';},set href(value){navigation.push(value);}};
  const window={location,__TAURI__:{event:{listen:async(name,cb)=>listener.set(name,cb)},core:{invoke:async(command,args)=>{invocations.push({command,args:{...args}});return {settings,providers:[],lastRoute:'Local'};}}}};
  vm.runInContext(src,vm.createContext({window,document,Event,URL}));
  return {nodes,listener,navigation,get,settings,invocations};
}
function descendants(e){return [e,...e.children.flatMap(descendants)];}
test('cloud panel uses masked inline input and narrowly scoped native save',async()=>{
  const shell=fixture();assert.equal(shell.navigation.length,0);
  shell.get('open-settings').dispatchEvent(new Event('click'));
  assert.equal(shell.navigation[0],'https://tauri.localhost/cloud-dialog/refresh');
  shell.listener.get('soulbot:cloud-state')({payload:{settings:shell.settings,providers:[{provider:'groq',name:'Groq',portal:'https://console.groq.com/keys',hasKey:false,status:'available to try',verifiedPlan:'Account plan not verified'}],lastRoute:'Local'}});
  assert.equal(shell.get('cloud-mode').textContent,'Mode: Local Only · Free models only');
  const items=descendants(shell.get('cloud-provider-list'));
  assert.ok(items.some(e=>e.textContent==='Configure provider'));
  const key=items.find(e=>e.type==='password');assert.ok(key);assert.equal(key.value,'');
  items.find(e=>e.textContent==='Configure provider').dispatchEvent(new Event('click'));
  items.find(e=>e.textContent==='Show key').dispatchEvent(new Event('click'));assert.equal(key.type,'text');
  key.value='synthetic-key';items.find(e=>e.textContent==='Hide key').dispatchEvent(new Event('click'));assert.equal(key.type,'password');
  items.find(e=>e.type==='checkbox').checked=true;
  items.find(e=>e.textContent==='Save provider').dispatchEvent(new Event('click'));
  await Promise.resolve();assert.equal(shell.invocations[0].command,'cloud_save_provider');assert.equal(shell.invocations[0].args.apiKey,'synthetic-key');assert.equal(key.value,'');assert.equal(shell.navigation.length,1);
});
test('cloud mode asks native dialog, never includes a configuration payload',()=>{
  const shell=fixture();
  shell.get('cloud-mode-auto').dispatchEvent(new Event('click'));
  assert.equal(shell.navigation[0],'https://tauri.localhost/cloud-dialog/automatic');
  assert.ok(!shell.navigation[0].includes('?'));
});

test('two AI mode buttons show the active mode and keep provider controls independent',()=>{
  const shell=fixture();shell.settings.providers[0].enabled=true;
  shell.listener.get('soulbot:cloud-state')({payload:{settings:{...shell.settings,cloudAutomatic:true,preferredProvider:'groq'},providers:[{provider:'groq',name:'Groq',hasKey:true}],lastRoute:'Groq'}});
  assert.match(shell.get('cloud-mode-auto').className,/is-active/);
  assert.doesNotMatch(shell.get('cloud-mode-local').className,/is-active/);
  shell.get('cloud-mode-local').dispatchEvent(new Event('click'));
  assert.equal(shell.navigation.at(-1),'https://tauri.localhost/cloud-dialog/local');
  shell.get('cloud-billing-select').checked=true;shell.get('cloud-billing-select').dispatchEvent(new Event('change'));
  assert.equal(shell.navigation.at(-1),'https://tauri.localhost/cloud-dialog/free-only');
});

test('bound providers sort first and enable/disable never collect a key again',()=>{
  const shell=fixture(),base=shell.settings.providers[0];
  const settings={...shell.settings,providers:[{...base,provider:'gemini',priority:0,enabled:false},{...base,provider:'groq',priority:2,enabled:false},{...base,provider:'cloudflare',priority:3,enabled:true}]};
  shell.listener.get('soulbot:cloud-state')({payload:{settings,providers:[{provider:'groq',hasKey:true},{provider:'gemini',hasKey:false},{provider:'cloudflare',hasKey:true}]}});
  const cards=shell.get('cloud-provider-list').children;
  assert.match(cards[0].className,/active/);assert.match(cards[1].className,/bound/);assert.match(cards[2].className,/unbound/);
  descendants(cards[0]).find(e=>e.textContent==='Disable').dispatchEvent(new Event('click'));
  descendants(cards[1]).find(e=>e.textContent==='Enable').dispatchEvent(new Event('click'));
  assert.deepEqual(shell.navigation,['https://tauri.localhost/cloud-dialog/disable/cloudflare','https://tauri.localhost/cloud-dialog/enable/groq']);
  assert.equal(shell.invocations.length,0);
});

test('parallel requests checkbox persists independently of Free only and mode',()=>{
  const shell=fixture();shell.listener.get('soulbot:cloud-state')({payload:{settings:{...shell.settings,raceFree:false},providers:[]}});
  assert.equal(shell.get('cloud-race-select').checked,false);
  shell.get('cloud-race-select').checked=true;shell.get('cloud-race-select').dispatchEvent(new Event('change'));
  assert.equal(shell.navigation.at(-1),'https://tauri.localhost/cloud-dialog/race-on');
  shell.get('cloud-race-select').checked=false;shell.get('cloud-race-select').dispatchEvent(new Event('change'));
  assert.equal(shell.navigation.at(-1),'https://tauri.localhost/cloud-dialog/race-off');
});
