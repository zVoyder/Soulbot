import test from 'node:test';
import assert from 'node:assert/strict';
import {Conversation, classifyAddress} from '../src/conversation.ts';
const build = () => {
  const log:string[]=[];
  const persona={id:'a',name:'A',soul:'Be concise',modelId:'local',voiceId:'piper'};
  const c=new Conversation(persona,{pause:()=>log.push('pause'),resume:()=>log.push('resume'),stop:()=>log.push('stop')});
  return {c,log,persona};
};
test('last direct request replaces its predecessor even when another participant asks',()=>{
  const {c}=build(), s=c.session;
  c.speechStart(s,'alice'); const old=c.speechEnd(s,'alice',{text:'prima',address:'direct'})!;
  c.speechStart(s,'bob'); const next=c.speechEnd(s,'bob',{text:'ultima',address:'direct'})!;
  assert.equal(old.signal.aborted,true); assert.equal(c.canPlay(old),false);
  assert.equal(next.request.speakerId,'bob'); assert.equal(next.request.text,'ultima'); assert.equal(c.canPlay(next),true);
});
test('side talk pauses and resumes; concurrent speakers keep playback paused',()=>{
  const {c,log}=build(), s=c.session;
  c.speechStart(s,'alice'); const t=c.speechEnd(s,'alice',{text:'prima',address:'direct'})!;
  c.speechStart(s,'bob'); c.speechStart(s,'carol');
  c.speechEnd(s,'bob',{text:'a Carol',address:'ambient'});
  assert.equal(c.canPlay(t),false);
  c.speechEnd(s,'carol');
  assert.equal(c.canPlay(t),true); assert.deepEqual(log,['stop','pause','pause','resume']);
});
test('changed persona cannot accept old audio or async completions',()=>{
  const {c,persona}=build(), s=c.session;
  c.speechStart(s,'alice'); const t=c.speechEnd(s,'alice',{text:'prima',address:'direct'})!;
  c.speechStart(s,'alice'); c.switchPersona({...persona,id:'b'});
  assert.equal(t.signal.aborted,true); assert.equal(c.speechEnd(s,'alice',{text:'late',address:'direct'}),undefined);
  c.speechStart(c.session,'alice');
  assert.equal(c.speechEnd(c.session,'alice',{text:'nuova',address:'direct'})?.personaId,'b');
});
test('opt-in direct alias and time-bounded same-speaker continuation',()=>{
  assert.equal(classifyAddress('Ehi Aurora, aiutami', ['Aurora'],'alice'),'direct');
  assert.equal(classifyAddress('Auroramente', ['Aurora'],'alice'),'ambient');
  assert.equal(classifyAddress('E domani?', ['Aurora'],'bob',{speakerId:'alice',elapsedMs:800}),'ambient');
  assert.equal(classifyAddress('E domani?', ['Aurora'],'alice',{speakerId:'alice',elapsedMs:800}),'follow-up');
  assert.equal(classifyAddress('E domani?', ['Aurora'],'alice',{speakerId:'alice',elapsedMs:13000}),'ambient');
});
test('a late transcription from an earlier speaker does not supersede a newer request',()=>{
  const {c}=build(), s=c.session;
  c.speechStart(s,'alice');
  c.speechStart(s,'bob');
  const current=c.speechEnd(s,'bob',{text:'più recente',address:'direct'})!;
  assert.equal(c.speechEnd(s,'alice',{text:'trascritta in ritardo',address:'direct'}),undefined);
  assert.equal(c.canPlay(current),true);
});
