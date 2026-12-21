import test from 'node:test';
import assert from 'node:assert/strict';
import {LiveTranscript,type TranscriptSource} from '../src/live-transcript.ts';
const discord:TranscriptSource={kind:'discord',sessionId:'one',guildId:'g1',channelId:'ch1',guildName:'First guild',channelName:'Voice'};
const alice={id:'a',name:'Alice'};
test('live transcript labels the source and finalizes an utterance once',()=>{
 const view=new LiveTranscript();
 view.open(discord);
 assert.equal(view.update('one','a','u','unapproved'),false);
 view.authorize('one',alice,true);
 assert.equal(view.update('one','a','u','a partial'),true);
 assert.equal(view.update('one','a','u','a complete utterance',true),true);
 assert.equal(view.update('one','a','u','late partial'),false);
 assert.deepEqual(view.snapshot()[0]?.source,discord);
 assert.equal(view.snapshot()[0]?.speaker.name,'Alice');
 assert.equal(view.snapshot()[0]?.text,'a complete utterance');
});
test('revocation and disconnect remove live text and block further stale updates',()=>{
 const view=new LiveTranscript();
 view.open(discord);view.open({kind:'windows',sessionId:'two'});
 view.authorize('one',alice,true);view.authorize('two',alice,true);
 view.update('one','a','first','Discord');view.update('two','a','second','Windows');
 view.authorize('one',alice,false);
 assert.equal(view.update('one','a','late','revoked'),false);
 assert.deepEqual(view.snapshot('one'),[]);
 assert.equal(view.snapshot('two')[0]?.text,'Windows');
 view.close('two');assert.deepEqual(view.snapshot(),[]);
});
test('rolling buffer is bounded and expires without persistence',()=>{
 let now=100;
 const view=new LiveTranscript({clock:()=>now,capacity:1,ttlMs:100});
 view.open(discord);view.authorize('one',alice,true);
 view.update('one','a','first','first'); now++;
 view.update('one','a','second','second');
 assert.deepEqual(view.snapshot().map(x=>x.text),['second']);
 now+=100;assert.deepEqual(view.snapshot(),[]);
});
