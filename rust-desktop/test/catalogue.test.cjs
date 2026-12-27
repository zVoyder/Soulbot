const vm=require('node:vm');
const fs=require('node:fs');
const assert=require('node:assert/strict');
const test=require('node:test');
const path=require('node:path');
const directory=path.join(__dirname,'..','web');
const script=fs.readFileSync(path.join(directory,'library.js'),'utf8');
const html=fs.readFileSync(path.join(directory,'index.html'),'utf8');
const tick=()=>new Promise(resolve=>setImmediate(resolve));

class Element extends EventTarget {
  constructor(tagName='div',id=''){
    super();this.tagName=tagName;this.id=id;this.dataset={};this.attributes=new Map();
    this.children=[];this.value='';this._text='';
  }
  append(...nodes){
    for(const node of nodes) {
      if(node?.tagName==='#fragment')this.children.push(...node.children);
      else this.children.push(node);
    }
  }
  replaceChildren(...nodes){this.children=[];this._text='';this.append(...nodes)}
  set textContent(value){this._text=String(value);this.children=[]}
  get textContent(){return this._text+this.children.map(n=>n.textContent).join('')}
  setAttribute(name,value){this.attributes.set(name,String(value))}
  removeAttribute(name){this.attributes.delete(name)}
  focus(){this.focused=true}
  click(){if(!this.disabled)this.dispatchEvent(new Event('click'))}
}
class Option extends Element {
  constructor(label,value){super('option');this.textContent=label;this.value=value}
}
function setup(overrides={}){
  const el=new Map([...html.matchAll(/\bid="([^"]+)"/g)].map(([,id])=>[id,new Element('div',id)]));
  const buttons=['talk','characters','models'].map(which=>{
    const button=new Element('button');button.dataset.screen=which;return button;
  });
  const a={id:'a',name:'Aurel',familyName:'',displayName:'',soul:'Be steady.',modelId:null,voiceId:null,avatarDataUrl:null};
  let activeId='a', saved=[a], updates;
  const calls=[];
  const snap=()=>({activeId,items:saved});
  const api={
    characters:async()=>snap(),
    saveCharacter:async input=>{
      calls.push(['save',input]);
      const current=saved.find(item=>item.id===input.id);
      if(current)saved=saved.map(item=>item.id===input.id?{...item,...input}:item);
      else saved=[...saved,{...input,id:'b',avatarDataUrl:null}];
      return snap();
    },
    activateCharacter:async({id})=>{calls.push(['activate',id]);activeId=id;return snap();},
    pickAvatar:async payload=>{
      calls.push(['pick',payload]);saved=saved.map(item=>item.id===payload.id?{...item,avatarDataUrl:'data:image/png;base64,AAAA'}:item);
      return snap();
    },
    removeAvatar:async({id})=>{calls.push(['remove',id]);saved=saved.map(item=>item.id===id?{...item,avatarDataUrl:null}:item);return snap();},
    models:async()=>[], onModelUpdate:fn=>{uploads(fn);return ()=>{};},
    ...overrides,
  };
  function uploads(fn){updates=fn;}
  const window=Object.assign(new EventTarget(),{soulbot:api,confirm:()=>true});
  const invoke={calls,el,buttons,window,emit:item=>updates?.(item)};
  window.addEventListener('soulbot:pause-talk',()=>calls.push(['pause']));
  vm.runInContext(script,vm.createContext({window,Event,Uint8Array,Option,document:{
    getElementById:id=>el.get(id),querySelectorAll:()=>buttons,createDocumentFragment:()=>new Element('#fragment'),
    createElement:tag=>new Element(tag),
  }}));
  return invoke;
}
test('character edits, local avatar bytes, activation stops Talk and leaves the mic off',async()=>{
  const shell=setup();await tick();
  shell.buttons[1].click();await tick();
  assert.equal(shell.el.get('screen-talk').hidden,true);
  assert.equal(shell.el.get('screen-characters').hidden,false);
  assert.equal(shell.el.get('talk-character').textContent,'Aurel');
  shell.el.get('new-character').click();
  shell.el.get('character-name').value='Mira';
  shell.el.get('character-family').value='Dawn';
  shell.el.get('character-soul').value='Be concise.';
  shell.el.get('character-stt').value='whisper-large-v3-quality';
  shell.el.get('character-form').dispatchEvent(new Event('submit',{cancelable:true}));
  await tick();
  assert.equal(shell.calls.find(([kind])=>kind==='save')[1].sttId,'whisper-large-v3-quality');
  assert.equal(shell.el.get('character-stt').value,'whisper-large-v3-quality');
  assert.equal(shell.el.get('character-name').value,'Mira');
  assert.equal(shell.el.get('talk-character').textContent,'Aurel');
  const input=shell.el.get('avatar-file');
  input.files=[{type:'image/png',size:3,name:'mira.png',arrayBuffer:async()=>Uint8Array.of(1,2,3).buffer}];
  input.dispatchEvent(new Event('change'));
  await tick();
  const [,payload]=shell.calls.find(([key])=>key==='pick');
  assert.equal(payload.id,'b');assert.deepEqual([...payload.bytes],[1,2,3]);
  assert.deepEqual(Object.keys(payload).sort(),['bytes','id']);
  assert.equal(shell.el.get('avatar-preview').children[0].src,'data:image/png;base64,AAAA');
  shell.el.get('activate-character').click();await tick();
  const index=shell.calls.findIndex(([key])=>key==='activate');
  assert.deepEqual(shell.calls[index-1],['pause']);
  assert.equal(shell.el.get('talk-character').textContent,'Mira Dawn');
  shell.el.get('remove-avatar').click();await tick();
  assert.equal(shell.el.get('avatar-preview').children.length,0);
  assert.equal(shell.el.get('avatar-preview').textContent,'MD');
});

test('download, cancel, progress and host-installed status are distinct',async()=>{
  const item={id:'a-local-model',kind:'llm',title:'Local model',bytes:1000,license:'MIT',status:'available'};
  const requested=[];let current=item, finishDownload;
  const shell=setup({
    models:async()=>[current,{id:'local-stt',kind:'stt',title:'Local transcription',status:'available'},{id:'ocal-voice',kind:'tts',title:'Local voice',status:'available'}],
    downloadModel:async({id})=>{requested.push(['download',id]);await new Promise(r=>{finishDownload=r;});},
    cancelModel:async({id})=>{requested.push(['cancel',id]);current=item;shell.emit(current);finishDownload();},
  });
  shell.buttons[2].click();await tick();assert.deepEqual(requested,[]);
  assert.equal(shell.el.get('packages-stt').children.length,1);
  assert.equal(shell.el.get('packages-tts').children.length,1);
  const card=shell.el.get('packages-llm').children[0],button=card.children[1],progress=card.children[2];
  button.click();await tick();assert.deepEqual(requested,[['download',item.id]]);
  current={...item,status:'downloading',receivedBytes:1000};shell.emit(current);
  assert.equal(button.textContent,'Cancel');
  assert.match(card.textContent,/verifying/);
  assert.equal(progress.value,1000);
  button.click();await tick();
  assert.deepEqual(requested,[['download',item.id],['cancel',item.id]]);
  assert.equal(button.textContent,'Download');
  current={...item,status:'installed'};shell.emit(current);
  assert.equal(button.textContent,'Installed');assert.equal(button.disabled,true);
  assert.equal(progress.hidden,true);
});


test('character selectors list installed usable packs and supported languages only; saved missing override is preserved',async()=>{
  const models=[
    {id:'llm-ready',kind:'llm',title:'Ready language model',status:'installed'},
    {id:'llm-download',kind:'llm',title:'Download language model',status:'available'},
    {id:'whisper-base-multilingual',kind:'stt',title:'Whisper',status:'installed',languages:[]},
    {id:'whisper-pending',kind:'stt',title:'Pending ASR',status:'downloading',languages:['fr']},
    {id:'piper-it-paola-medium',kind:'tts',title:'Paola',status:'installed',languages:['it-IT']},
    {id:'linnet-en-f1',kind:'tts',title:'Linnet female',status:'installed',languages:['en']},
    {id:'linnet-en-35m',kind:'tts',title:'Linnet engine package',status:'installed',languages:['en']},
    {id:'piper-fr-siwis-medium',kind:'tts',title:'Siwis',status:'available',languages:['fr-FR']},
  ];
  const shell=setup({characters:async()=>({activeId:'a',items:[{id:'a',name:'Aurel',soul:'Be steady.',modelId:'llm-download',language:'de'}]}),models:async()=>models});
  await tick();shell.buttons[1].click();await tick();await tick();
  const options=id=>shell.el.get(id).children;
  assert.deepEqual(options('character-model').map(o=>o.value),['','llm-ready','llm-download']);
  assert.equal(options('character-model').at(-1).disabled,true);
  assert.equal(shell.el.get('character-model').value,'llm-download');
  assert.deepEqual(options('character-stt').map(o=>o.value),['','whisper-base-multilingual']);
  assert.deepEqual(options('character-voice').map(o=>o.value),['','piper-it-paola-medium','linnet-en-f1']);
  assert.deepEqual(options('character-language').map(o=>o.value),['auto','it','en','de']);
  assert.equal(options('character-language').at(-1).disabled,true);
  shell.emit({...models.at(-1),status:'installed'});
  assert.deepEqual(options('character-language').map(o=>o.value),['auto','it','en','fr','de']);
  assert.deepEqual(options('character-voice').map(o=>o.value),['','piper-it-paola-medium','linnet-en-f1','piper-fr-siwis-medium']);
});

test('three package tabs retain independent searches; downloads remain discoverable',async()=>{
  const shell=setup({models:async()=>[
    {id:'llm-ready',kind:'llm',title:'Qwen model',status:'installed'},
    {id:'whisper-base-multilingual',kind:'stt',title:'Whisper',status:'installed'},
    {id:'piper-it-paola-medium',kind:'tts',title:'Paola',status:'available',languages:['it-IT']},
    {id:'linnet-en-f1',kind:'tts',title:'Linnet female',status:'installed',languages:['en']},
  ]});
  await tick();shell.buttons[2].click();await tick();
  assert.equal(shell.el.get('package-section-llm').hidden,false);
  assert.equal(shell.el.get('package-section-tts').hidden,true);
  shell.el.get('package-tab-tts').click();
  assert.equal(shell.el.get('package-section-tts').hidden,false);
  assert.equal(shell.el.get('package-section-llm').hidden,true);
  const search=shell.el.get('package-search-tts'),rows=shell.el.get('packages-tts').children;
  search.value='italiano';search.dispatchEvent(new Event('input'));
  assert.equal(rows[0].hidden,false);assert.equal(rows[1].hidden,true);
  assert.equal(rows[0].children[1].textContent,'Download');
  shell.el.get('package-tab-stt').click();
  const sttSearch=shell.el.get('package-search-stt');
  sttSearch.value='no match';sttSearch.dispatchEvent(new Event('input'));
  assert.equal(shell.el.get('package-empty-stt').hidden,false);
  shell.el.get('package-tab-tts').click();assert.equal(search.value,'italiano');
  search.value='';search.dispatchEvent(new Event('input'));
  assert.ok(rows.every(row=>!row.hidden));
});

test('Ollama external setup is visible and only a detected local model is selectable',async()=>{
  const requested=[];
  const shell=setup({models:async()=>[
      {id:'ollama-engine',kind:'llm',title:'Ollama · local engine',status:'external'},
      {id:'ollama:qwen3:4b',kind:'llm',title:'Ollama · qwen3:4b',status:'installed'}
    ],downloadModel:async({id})=>{requested.push(id);}});
  await tick();shell.buttons[2].click();await tick();
  const card=shell.el.get('packages-llm').children[0];assert.match(card.textContent,/Ollama setup/);
  card.children[1].click();await tick();assert.deepEqual(requested,['ollama-engine']);
  shell.buttons[1].click();await tick();
  assert.deepEqual(shell.el.get('character-model').children.map(o=>o.value),['','ollama:qwen3:4b']);
  shell.el.get('character-model').value='ollama:qwen3:4b';
  shell.el.get('character-form').dispatchEvent(new Event('submit',{cancelable:true}));await tick();
  assert.equal(shell.calls.find(([key])=>key==='save')[1].modelId,'ollama:qwen3:4b');
});
