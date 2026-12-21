'use strict';
const assert=require('node:assert/strict');
const fs=require('node:fs');
const path=require('node:path');
const vm=require('node:vm');
const test=require('node:test');
const source=fs.readFileSync(path.join(__dirname,'..','web','tauri-bridge.js'),'utf8');
test('character and model commands carry only validated workspace payloads',async()=>{
  const calls=[],listeners=new Map();
  const window={__TAURI__:{
    core:{invoke:async(command,payload)=>{calls.push(JSON.stringify({command,payload}));}},
    event:{listen:async(name,cb)=>{listeners.set(name,cb);return ()=>listeners.delete(name);}},
  }};
  vm.runInNewContext(source,{window,Uint8Array});
  const api=window.soulbot;
  await api.characters();
  await api.saveCharacter({name:'Mario',soul:'Warm tone'});
  await api.activateCharacter({id:'mario'});
  assert.throws(()=>api.pickAvatar({id:'mario',bytes:'/home/local/file.png'}),/PNG or JPEG/);
  await api.pickAvatar({id:'mario',bytes:Uint8Array.from([137,80,78,71])});
  await api.removeAvatar({id:'mario'});
  await api.models();
  await api.downloadModel({id:'qwen35-4b-q4km',url:'https://not-allowed.invalid'});
  await api.cancelModel({id:'qwen35-4b-q4km'});
  assert.deepEqual(calls.map(JSON.parse),[
    {command:'characters'},{command:'save_character',payload:{draft:{name:'Mario',soul:'Warm tone'}}},
    {command:'activate_character',payload:{id:'mario'}},
    {command:'pick_avatar',payload:{id:'mario',bytes:[137,80,78,71]}},
    {command:'remove_avatar',payload:{id:'mario'}},{command:'models'},
    {command:'download_model',payload:{id:'qwen35-4b-q4km'}},{command:'cancel_model',payload:{id:'qwen35-4b-q4km'}},
  ]);
  let seen;
  const unsubscribe=api.onModelUpdate(model=>{seen=model;});
  await Promise.resolve();
  listeners.get('soulbot:model-update')({payload:{id:'qwen35-4b-q4km',status:'installed'}});
  assert.equal(seen.status,'installed');
  unsubscribe();
  assert.equal(listeners.size,0);
});
