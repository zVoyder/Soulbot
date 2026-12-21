import test from 'node:test';
import assert from 'node:assert/strict';
import {MemoryStore} from '../src/memory.ts';
test('memory requires consent and is scoped to the persona, server and Discord account',()=>{
  const db=new MemoryStore(':memory:');
  const scope={personaId:'a',guildId:'g',discordUserId:'alice'};
  try {
    assert.equal(db.remember(scope,'one','prefers short replies',42),false);
    db.consent('g','alice',true);
    assert.equal(db.remember(scope,'one','prefers short replies',42),true);
    assert.equal(db.list(scope)[0]?.fact,'prefers short replies');
    assert.deepEqual(db.list({...scope,personaId:'b'}),[]);
    assert.deepEqual(db.list({...scope,guildId:'other'}),[]);
    assert.deepEqual(db.list({...scope,discordUserId:'bob'}),[]);
    db.consent('g','alice',false);
    assert.deepEqual(db.list(scope),[]);
    assert.equal(db.remember(scope,'two','must not persist',43),false);
  } finally {db.close();}
});
test('the same character recognizes the same person in two guilds without transferring private server facts',()=>{
  const db=new MemoryStore(':memory:');
  const first={personaId:'mario',guildId:'guild-1',discordUserId:'denis'};
  const second={...first,guildId:'guild-2'};
  try{
    db.consent('guild-1','denis',true);
    assert.equal(db.rememberPortable(first,'p1','likes short answers','personal-approved'),false);
    db.setCharacterContinuity('mario','denis',true);
    assert.equal(db.remember(first,'g1','private project notes from server one'),true);
    assert.equal(db.rememberPortable(first,'g1','private project notes from server one','guild-only'),false);
    assert.equal(db.rememberPortable(first,'p1','likes short answers','personal-approved'),true);
    assert.deepEqual(db.conversationContext(second).personal.map(x=>x.fact),['likes short answers']);
    assert.deepEqual(db.conversationContext(second).guildOnly,[]);
    assert.deepEqual(db.conversationContext({...second,discordUserId:'other'}).personal,[]);
    assert.deepEqual(db.conversationContext({...second,personaId:'other-character'}).personal,[]);
    db.consent('guild-1','denis',false);
    assert.deepEqual(db.conversationContext(second).personal,[]);
  } finally {db.close();}
});
test('revoking character continuity leaves unrelated server memory untouched',()=>{
  const db=new MemoryStore(':memory:');
  const s={personaId:'mario',guildId:'guild',discordUserId:'denis'};
  try{
    db.consent('guild','denis',true);
    db.setCharacterContinuity('mario','denis',true);
    db.remember(s,'private','private detail');
    assert.equal(db.rememberPortable(s,'personal','prefers plain English','personal-approved'),true);
    db.setCharacterContinuity('mario','denis',false);
    assert.deepEqual(db.listPortable('mario','denis'),[]);
    assert.equal(db.list(s).length,1);
  } finally {db.close();}
});
