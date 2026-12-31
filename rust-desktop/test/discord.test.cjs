const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const assert=require('node:assert/strict');
const test=require('node:test');
const sources=['tauri-bridge.js','discord.js'].map(name=>fs.readFileSync(path.join(__dirname,'..','web',name),'utf8'));
const markup=fs.readFileSync(path.join(__dirname,'..','web/index.html'),'utf8');
class Element extends EventTarget{
  value='';hidden=false;textContent='';disabled=false;children=[];
  append(item){this.children.push(item);}
  replaceChildren(){this.children=[];}
  get childElementCount(){return this.children.length;}
  get firstElementChild(){return {remove:()=>this.children.shift()};}
}
const ticks=()=>new Promise(resolve=>setImmediate(resolve));
async function build(available, phase='off',routeActive=true){
  const commands=[],events=new Map(),elements=new Map(),tab=new Element();
  tab.hidden=true;
  const get=id=>{if(!elements.has(id))elements.set(id,new Element());return elements.get(id);};
  const window={__TAURI__:{
    core:{invoke:async(name,body)=>{
      commands.push([name,body]);
      if(name==='discord_status')return {available,phase,diagnostics:phase==='gatewayTaskRunning'?{routeActive,ticks:4,speakingPackets:3,unknownSpeakers:1,eligiblePackets:2,decodedPackets:2,queuedFrames:2,droppedFrames:0}:null};
      if(name==='discord_invite')return 'Invite opened. Choose your server in Discord.';
      if(name==='discord_start'){phase='gatewayTaskRunning';return null;}
      if(name==='discord_stop'){phase='off';return null;}
      if(name==='discord_configure')return true;
      if(name==='discord_open_portal')return null;
    }},
    event:{listen:async(name,cb)=>{events.set(name,cb);return ()=>events.delete(name);}},
  },setInterval(){}};
  const sandbox=vm.createContext({window,document:{getElementById:get,querySelector:()=>tab,createElement:()=>new Element()}});
  sources.forEach(src=>vm.runInContext(src,sandbox));
  await ticks();
  return {commands,events,get,tab};
}
test('supported and unsupported builds do not start or invite Discord on open',async()=>{
  for(const enabled of [true,false]){
    const shell=await build(enabled);
    assert.deepEqual(shell.commands.map(([command])=>command),['discord_status']);
    assert.equal(shell.tab.hidden,!enabled);
  }
});
test('Discord page has a three-step guide and never exposes a renderer credential input',()=>{
  const panel=markup.match(/<section id="screen-discord"[\s\S]*?<\/section>/)[0];
  assert.equal((panel.match(/<button\b/g)||[]).length,4);
  assert.match(panel,/Start hosting/);
  assert.match(panel,/Invite to Server/);
  assert.doesNotMatch(panel,/<(?:input|textarea|select|form)\b/);
  assert.match(panel,/Enter bot token/);
  assert.match(panel,/Developer Portal/);
  assert.doesNotMatch(panel,/Allowed server|Allowed voice|Discord live transcript/i);
});
test('Invite opens native official setup without passing guilds, owner, token or voice rooms',async()=>{
  const shell=await build(true);
  shell.get('discord-invite').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_invite')[1],undefined);
  assert.match(shell.get('discord-status').textContent,/Choose your server in Discord/);
  assert.ok(!shell.commands.some(([cmd])=>['discord_start','discord_configure','discord_forget'].includes(cmd)));
});
test('Invite remains available when already hosting for additional servers',async()=>{
  const shell=await build(true,'gatewayTaskRunning');
  assert.equal(shell.get('discord-invite').disabled,false);
  shell.get('discord-invite').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='discord_invite').length,1);
});
test('no invite while stopping',async()=>{
  const shell=await build(true,'stopping');
  assert.equal(shell.get('discord-invite').disabled,true);
  shell.get('discord-invite').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.filter(([cmd])=>cmd==='discord_invite').length,0);
});


test('guide opens only fixed official portal and protected native credential prompt, never sends a token',async()=>{
  const shell=await build(true);
  shell.get('discord-portal').dispatchEvent(new Event('click'));await ticks();
  shell.get('discord-configure').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_open_portal')[1],undefined);
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_configure')[1],undefined);
  assert.match(shell.get('discord-status').textContent,/token saved securely/);
  const hosting=await build(true,'gatewayTaskRunning');
  assert.equal(hosting.get('discord-configure').disabled,true);
});

test('Start and stop hosting are explicit actions separate from invitation and work without passing a token',async()=>{
  const shell=await build(true);
  assert.equal(shell.get('discord-host').textContent,'Start hosting');
  shell.get('discord-host').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_start')[1],undefined);
  assert.equal(shell.get('discord-host').textContent,'Stop hosting');
  assert.match(shell.get('discord-status').textContent,/Online/);
  assert.match(shell.get('discord-transport-counters').textContent,/2 decoded/);
  assert.equal(shell.get('discord-transport').hidden,false);
  shell.get('discord-host').dispatchEvent(new Event('click'));await ticks();
  assert.equal(shell.commands.find(([cmd])=>cmd==='discord_stop')[1],undefined);
  assert.equal(shell.get('discord-host').textContent,'Start hosting');
  assert.ok(!shell.commands.some(([cmd])=>cmd==='discord_invite'));
});

test('online gateway without a current voice route shows a join prompt, not stale counters',async()=>{
 const shell=await build(true,'gatewayTaskRunning',false);
 assert.match(shell.get('discord-transport-counters').textContent,/No active voice channel.*\/join/);
 assert.doesNotMatch(shell.get('discord-transport-counters').textContent,/decoded/);
});

test('safe Discord turn diagnostic appears without revealing raw engine text',async()=>{
  const shell=await build(true,'gatewayTaskRunning');
  shell.events.get('soulbot:discord-turn-state')({payload:'asrFailed'});
  shell.tab.dispatchEvent(new Event('click'));await ticks();
  assert.match(shell.get('discord-transport-counters').textContent,/Local speech recognition failed/);
  shell.events.get('soulbot:discord-turn-state')({payload:'private backend text'});
  shell.tab.dispatchEvent(new Event('click'));await ticks();
  assert.doesNotMatch(shell.get('discord-transport-counters').textContent,/private backend text/);
});
test('Talk uses joined voice, not gateway readiness; transfer drops prior captions and hides local call controls',()=>{
  const renderer=fs.readFileSync(path.join(__dirname,'..','web','renderer.js'),'utf8');
  const lifecycle=renderer.slice(renderer.indexOf('let prewarmSequence=0,discordStatus'),renderer.indexOf('function cancelCompanion()'));
  const listeners=new Map(),output=[],stages=[],removed=[];
  let caption,clears=0;
  const window={addEventListener:(type,fn)=>listeners.set(type,fn)};
  const ctx=vm.createContext({window,workspaceTalk:true,api:{onDiscordCaption:fn=>{caption=fn;}},
    clearTranscript:()=>clears++,cancelCompanion(){},prepareCompanion(){},stopRingback(){},
    append:(...args)=>{output.push(args);return {row:{dataset:{}},text:{textContent:args[1]}};},removeLiveEntry:entry=>removed.push(entry.text.textContent),show:(_,stage)=>stages.push(stage)});
  const status=detail=>listeners.get('soulbot:discord-status')({detail});
  vm.runInContext(lifecycle,ctx);
  const a={phase:'gatewayTaskRunning',hostingSelected:true,voiceJoined:false,personaRevision:'1'};
  status(a);assert.match(stages.at(-1),/use \/join/);
  caption({personaRevision:'1',speaker:'101',text:'not in voice'});assert.equal(output.length,0);
  status({...a,voiceJoined:true});assert.equal(stages.at(-1),'Online on Discord');
  caption({personaRevision:'1',speaker:'101',text:'Ciao'});assert.deepEqual(output.pop(),['discord','Ciao','Discord · Speaker 101']);
  ctx.workspaceTalk=false;caption({personaRevision:'1',speaker:'101',text:'while away from Talk'});assert.deepEqual(output.pop(),['discord','while away from Talk','Discord · Speaker 101']);
  caption({personaRevision:'1',speaker:'companion',role:'assistant',text:'Ciao, come va?',modelLabel:'Local · qwen'});assert.deepEqual(output.pop(),['soulbot','Ciao, come va?',undefined,'Local · qwen']);
  const preview=(id,text,state='preview')=>caption({personaRevision:'1',speaker:'companion',role:'assistant',captionId:id,captionState:state,text,modelLabel:'Local · qwen'});
  preview('1','Already spoken.');assert.equal(output.pop()[1],'Already spoken.');
  preview('1','','complete');preview('1','','retract');assert.equal(removed.length,0);
  preview('2','Not finished.');assert.equal(output.pop()[1],'Not finished.');
  preview('2','Not finished.');assert.equal(output.length,0);
  preview('2','','retract');assert.deepEqual(removed,['Not finished.']);
  preview('2','','retract');assert.equal(removed.length,1);
  ctx.workspaceTalk=true;assert.equal(stages.at(-1),'Online on Discord');
  status({...a,voiceJoined:true,switchingCompanion:true,personaRevision:'2'});
  assert.equal(stages.at(-1),'Switching Companion…');
  caption({personaRevision:'1',speaker:'101',text:'stale'});assert.equal(output.length,0);
  status({...a,voiceJoined:true,personaRevision:'2'});
  caption({personaRevision:'1',speaker:'101',text:'stale'});assert.equal(output.length,0);
  caption({personaRevision:'2',speaker:'202',speakerName:'Alice',text:'Buongiorno'});assert.deepEqual(output.pop(),['discord','Buongiorno','Discord · Alice']);
  status({...a,voiceJoined:false,personaRevision:'2'});assert.match(stages.at(-1),/use \/join/);assert.ok(clears>=4);
  assert.match(renderer,/ui\.talk\.hidden=!!discord;/);
  assert.match(renderer,/ui\['mute-mic'\]\.hidden=!!discord;/);
  assert.match(renderer,/async function start\(\) \{\n  if \(discordPresentation\(\)/);
});
test('native transfer is restricted to actual active selection, not profile edits or tab navigation',()=>{
  const main=fs.readFileSync(path.join(__dirname,'..','src','main.rs'),'utf8');
  const editor=main.split('fn save_character(')[1].split('fn pick_avatar(')[0];
  const [save,select]=editor.split('fn activate_character(');
  assert.doesNotMatch(save,/transfer_discord_host|discord\.stop/);
  assert.match(select,/if current!=snapshot\.active_id[\s\S]*transfer_discord_host/);
  assert.doesNotMatch(select,/discord\.stop/);
  assert.match(main,/fn discord_stop[\s\S]*?desktop\.discord\.stop\(\)/);
});
