'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const test=require('node:test');
const sources=['tauri-bridge.js','archive.js'].map(file=>fs.readFileSync(path.join(__dirname,'..','web',file),'utf8'));
class Element extends EventTarget {
  value=''; textContent=''; dataset={}; children=[]; hidden=false; checked=false; disabled=false; attrs={};
  replaceChildren(...nodes){this.children=nodes;}
  append(...nodes){this.children.push(...nodes);}
  setAttribute(name,value){this.attrs[name]=value;}
}
const settle=async()=>{for(let i=0;i<3;i++)await new Promise(r=>setImmediate(r));};
test('History uses local IPC consent, literal search, safe text and scoped deletion from the desktop UI',async()=>{
  const nav=new Element(), nodes=new Map(), listeners=new Map(), calls=[], confirmations=[];
  let consent=true;
  let entries=[{id:'utterance-1',text:'<img src=x onerror=alert(1)> caffè',timestampMs:90000}];
  const window={confirm:message=>{confirmations.push(message);return true;},__TAURI__:{
    core:{invoke:async(command,body)=>{
      calls.push(JSON.parse(JSON.stringify({command,body})));
      if(command==='archive_history')return {personaId:'character-1',personaName:'Nerea',archiveEnabled:consent,
        entries:body.query && body.query!=='caffè'?[]:entries};
      assert.equal(body.personaId,'character-1');
      if(command==='archive_set_consent'){consent=body.enabled;return;}
      if(command==='archive_delete'){entries=entries.filter(item=>item.id!==body.id);return true;}
      if(command==='archive_clear'){const count=entries.length;entries=[];return count;}
      throw Error('Unexpected request');
    }},
    event:{listen:async(name,cb)=>{listeners.set(name,cb);return ()=>listeners.delete(name);}},
  }};
  const document={
    getElementById(id){if(!nodes.has(id))nodes.set(id,new Element());return nodes.get(id);},
    createElement(){return new Element();},
    querySelector(selector){assert.equal(selector,'[data-screen="history"]');return nav;},
  };
  const ctx=vm.createContext({window,document,Uint8Array,Event});
  for(const src of sources)vm.runInContext(src,ctx);
  const el=id=>nodes.get(id), action=(target,type)=>target.dispatchEvent(new Event(type,{cancelable:true}));
  assert.equal(el('history-consent').disabled,true);
  action(nav,'click');await settle();
  assert.equal(el('history-persona').textContent,'Active character: Nerea');
  assert.equal(el('history-consent').textContent,'Pause saving captions');
  assert.equal(el('history-consent').disabled,false);
  assert.equal(el('history-entries').children[0].children[0].children[1].textContent,entries[0].text);
  assert.equal(el('history-entries').children[0].children[0].children[1].children.length,0);
  action(el('history-consent'),'click');await settle();
  assert.equal(el('history-consent').textContent,'Resume saving captions');
  assert.match(el('history-feedback').textContent,/Existing captions stay/);
  action(el('history-consent'),'click');await settle();
  assert.equal(el('history-consent').textContent,'Pause saving captions');
  assert.match(el('history-feedback').textContent,/next time you start Talk/);
  el('history-query').value='missing';action(el('history-search-form'),'submit');await settle();
  assert.equal(el('history-entries').children.length,0);
  assert.match(el('history-empty').textContent,/No captions match/);
  el('history-query').value='caffè';action(el('history-search-form'),'submit');await settle();
  action(el('history-entries').children[0].children[1],'click');await settle();
  assert.equal(confirmations.length,1);
  assert.equal(el('history-entries').children.length,0);
  action(el('history-clear'),'click');await settle();
  assert.equal(confirmations.length,2);
  assert.ok(calls.some(({command,body})=>command==='archive_delete'&&body.id==='utterance-1'));
  assert.ok(calls.every(({command,body})=>!Object.hasOwn(body,'speakerId')&&!Object.hasOwn(body,'guildId')));
  listeners.get('soulbot:archive-warning')({payload:'No capture was saved.'});
  assert.equal(el('history-talk-warning').textContent,'No capture was saved.');
});

