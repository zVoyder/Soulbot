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
