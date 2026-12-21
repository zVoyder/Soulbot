const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const sources=['tauri-bridge.js','discord.js'].map(name=>fs.readFileSync(path.join(__dirname,'..','web',name),'utf8'));
class Element extends EventTarget{
  value='';hidden=false;textContent='';disabled=false;children=[];
  append(item){this.children.push(item);}
  replaceChildren(){this.children=[];}
  get childElementCount(){return this.children.length;}
  get firstElementChild(){return {remove:()=>this.children.shift()};}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(available){
  const commands=[],events=new Map(),elements=new Map(),tab=new Element();
  tab.hidden=true;
  const get=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const window={__TAURI__:{
    core:{invoke:async(name,body)=>{
      commands.push([name,body]);
      if(name==='discord_status')return {available,phase:'off'};
      if(name==='discord_configure')return true;
    }},
    event:{listen:async(name,cb)=>{events.set(name,cb);return ()=>events.delete(name);}},
  },setInterval(){}};
  const sandbox=vm.createContext({window,document:{getElementById:get,querySelector:()=>tab,createElement:()=>new Element()}});
  sources.forEach(src=>vm.runInContext(src,sandbox));
  await ticks();
  return {commands,events,get,tab};
}
test('supported and unsupported builds both start without starting Discord',async()=>{
  for(const enabled of [true,false]){
    const shell=await build(enabled);
    assert.deepEqual(shell.commands.map(([command])=>command),['discord_status']);
    assert.equal(shell.tab.hidden,!enabled);
  }
});
test('native credential prompt and explicit host use narrow payloads',async()=>{
  const shell=await build(true);
  shell.get('discord-configure').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_configure')[1],undefined);
  shell.get('discord-owner').value='175928847299117063';
  shell.get('discord-guilds').value='200000000000000001';
  shell.get('discord-rooms').value='200000000000000001:200000000000000002';
  shell.get('discord-config').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  const [,payload]=shell.commands.find(([cmd])=>cmd==='discord_start');
  assert.deepEqual(JSON.parse(JSON.stringify(payload)),{
    owner:'175928847299117063',guilds:['200000000000000001'],rooms:[['200000000000000001','200000000000000002']],
  });
});
test('renderer refuses a voice room outside its configured guild list',async()=>{
  const shell=await build(true);
  shell.get('discord-owner').value='175928847299117063';
  shell.get('discord-guilds').value='200000000000000001';
  shell.get('discord-rooms').value='200000000000000003:200000000000000002';
  shell.get('discord-config').dispatchEvent(new Event('submit',{cancelable:true}));await ticks();
  assert.ok(!shell.commands.some(([cmd])=>cmd==='discord_start'));
  assert.match(shell.get('discord-status').textContent,/approved server:voice channel pair/);
});
