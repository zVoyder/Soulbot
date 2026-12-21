import test from 'node:test';
import assert from 'node:assert/strict';
import {TranscriptArchive,type ArchiveSegment,type ArchiveScope} from '../src/transcript-archive.ts';
const scope:ArchiveScope={route:'discord',guildId:'g1',channelId:'ch1'};
const row:ArchiveSegment={scope,sessionId:'s',speakerId:'alice',speakerName:'Alice',utteranceId:'u',text:'Città di ferro',final:true,at:1};
test('archives final captions only with separate opt-in; keeps speaker attribution',()=>{
 const db=new TranscriptArchive(':memory:');
 try{
  assert.equal(db.add(row),false);
  db.setOptIn(scope,'alice',true);
  assert.equal(db.add({...row,final:false}),false);
  assert.equal(db.add(row),true);
  assert.equal(db.add(row),false);
  assert.equal(db.search(scope,{query:'citta'})[0]?.speakerName,'Alice');
  assert.deepEqual(db.search({...scope,guildId:'g2'},{query:'ferro'}),[]);
  assert.deepEqual(db.search(scope,{speakerId:'bob'}),[]);
 } finally{db.close();}
});
test('revocation stops future retention; deletion removes captions and search hits',()=>{
 const db=new TranscriptArchive(':memory:');
 try{
  db.setOptIn(scope,'alice',true); db.add(row);
  db.setOptIn(scope,'alice',false);
  assert.equal(db.add({...row,utteranceId:'later'}),false);
  assert.equal(db.search(scope,{query:'ferro'}).length,1);
  assert.equal(db.deleteSpeaker(scope,'alice'),1);
  assert.deepEqual(db.search(scope,{query:'ferro'}),[]);
 } finally{db.close();}
});
