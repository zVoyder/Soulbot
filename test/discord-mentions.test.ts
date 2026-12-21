import test from 'node:test';
import assert from 'node:assert/strict';
import {acceptMention,type MentionInput} from '../src/discord-mentions.ts';
const id='111111111111111111';
const base:MentionInput={botId:id,guildId:'guild',channelId:'general',authorId:'member',messageId:'m',
  mentionIds:[id],content:`Hi <@${id}> <@222222222222222222>`,authorIsBot:false,isWebhook:false,canReply:true};
test('direct bot mentions work in any accessible channel or thread of the configured server',()=>{
  const scope=new Set(['guild']);
  for(const channelId of ['general','project','thread']){
    assert.deepEqual(acceptMention(scope,{...base,channelId}),{guildId:'guild',channelId,authorId:'member',messageId:'m',text:'Hi  <@222222222222222222>'});
  }
});
test('bot chatter, unmentioned chatter, DMs and inaccessible or unapproved channels are ignored',()=>{
  const scope=new Set(['guild']);
  for(const patch of [{guildId:null},{guildId:'elsewhere'},{authorIsBot:true},{isWebhook:true},{mentionIds:[]},{canReply:false}]){
    assert.equal(acceptMention(scope,{...base,...patch}),undefined);
  }
});
