export type MentionInput = {
  botId:string;
  guildId:string|null;
  channelId:string;
  authorId:string;
  messageId:string;
  authorIsBot:boolean;
  isWebhook:boolean;
  mentionIds:readonly string[];
  content:string;
  canReply:boolean;
};
export type MentionTurn = {guildId:string; channelId:string; authorId:string; messageId:string; text:string};

export function acceptMention(guilds:ReadonlySet<string>, event:MentionInput):MentionTurn|undefined {
  const {botId,guildId,channelId,authorId,messageId}=event;
  if (!botId||!guildId||!guilds.has(guildId)||!channelId||!authorId||!messageId||
      !event.canReply||event.authorIsBot||event.isWebhook||!event.mentionIds.includes(botId)) return;
  const text=event.content.replace(/<@!?(\d+)>/gu,(all,id)=>id===botId?'':all).trim();
  return {guildId,channelId,authorId,messageId,text};
}
