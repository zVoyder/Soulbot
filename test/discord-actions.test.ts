import test from 'node:test';
import assert from 'node:assert/strict';
import {planDiscordPost, postToDiscord, type TextDestination} from '../src/discord-actions.ts';
const actor={actorId:'owner',guildId:'guild-1'};
const guilds=new Set(['guild-1']);
const channel:TextDestination={guildId:'guild-1',id:'111111111111111111',name:'announcements',kind:'text',readable:true,writable:true};
test('name resolution stays in the active guild and does not pick among duplicates',()=>{
 assert.equal(planDiscordPost('owner',guilds,actor,{channel:'#ANNOUNCEMENTS',body:'Hello'},[channel,{...channel,guildId:'other'}]).kind,'ready');
 assert.equal(planDiscordPost('owner',guilds,actor,{channel:'announcements',body:'Hello'},[channel,{...channel,id:'222222222222222222'}]).kind,'ambiguous');
 assert.equal(planDiscordPost('owner',guilds,actor,{channel:'announcements',body:'Hello'},[{...channel,readable:false}]).kind,'missing');
 assert.equal(planDiscordPost('owner',guilds,actor,{channel:'announcements',body:'Hello'},[{...channel,writable:false}]).kind,'denied');
});
test('only the authorized actor triggers an exact send; mentions cannot ping by default',async()=>{
 const list=async()=>[channel];
 const send=async(id:string,args:{content:string;allowedMentions:{parse:never[];repliedUser:false}})=>{
  assert.equal(id,channel.id);assert.equal(args.content,'Hello @everyone');
  assert.deepEqual(args.allowedMentions,{parse:[],repliedUser:false});return {id:'message-1'};
 };
 assert.equal((await postToDiscord('owner',guilds,{actorId:'guest',guildId:'guild-1'},{channel:'announcements',body:'Hi'},async()=>{throw new Error('must not enumerate')},send)).kind,'denied');
 assert.deepEqual(await postToDiscord('owner',guilds,actor,{channel:`<#${channel.id}>`,body:'Hello @everyone'},list,send),{kind:'sent',guildId:'guild-1',channelId:channel.id,messageId:'message-1'});
});
