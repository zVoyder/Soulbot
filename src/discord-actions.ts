export type TextDestination = {guildId:string; id:string; name:string; readable:boolean; writable:boolean; kind:'text'|'announcement'|'thread'|'unavailable'};
export type RequestContext = {actorId:string; guildId?:string};
export type PostRequest = {channel:string; body:string};
type DestinationResult =
  | {kind:'ready'; channel:TextDestination; body:string}
  | {kind:'ambiguous'; channels:Pick<TextDestination,'id'|'name'>[]}
  | {kind:'denied'|'invalid'|'missing'};
type DiscordWriter = (channelId:string, message:{content:string; allowedMentions:{parse:never[];repliedUser:false}})=>Promise<{id:string}>;
const clean=(value:string)=>value.normalize('NFKC').trim().toLowerCase().replace(/^#/u,'');

export function planDiscordPost(
  ownerId:string, allowedGuilds:ReadonlySet<string>, context:RequestContext,
  request:PostRequest, visible:readonly TextDestination[],
):DestinationResult{
  if(!ownerId||context.actorId!==ownerId||!context.guildId||!allowedGuilds.has(context.guildId)) return {kind:'denied'};
  if(typeof request.body!=='string'||typeof request.channel!=='string'||!request.body.trim()||request.body.length>2000||!clean(request.channel)) return {kind:'invalid'};
  const key=clean(request.channel);
  const scope=visible.filter(d=>d.guildId===context.guildId&&d.readable&&d.kind!=='unavailable');
  const mention=/^<#(\d{17,20})>$/u.exec(key)?.[1];
  const id=mention ?? (/^\d{17,20}$/u.test(key)?key:undefined);
  const matched=id?scope.filter(d=>d.id===id):scope.filter(d=>clean(d.name)===key);
  if(!matched.length)return {kind:'missing'};
  if(matched.length>1)return {kind:'ambiguous',channels:matched.map(({id,name})=>({id,name}))};
  const channel=matched[0];
  if(!channel.writable)return {kind:'denied'};
  return {kind:'ready',channel,body:request.body};
}

export async function postToDiscord(
  ownerId:string,
  allowedGuilds:ReadonlySet<string>,
  context:RequestContext,
  request:PostRequest,
  list:(guildId:string)=>Promise<readonly TextDestination[]>,
  send:DiscordWriter,
){
  if(!ownerId||context.actorId!==ownerId||!context.guildId||!allowedGuilds.has(context.guildId)) return {kind:'denied'} as const;
  const planned=planDiscordPost(ownerId,allowedGuilds,context,request,await list(context.guildId));
  if(planned.kind!=='ready')return planned;
  const sent=await send(planned.channel.id,{content:planned.body,allowedMentions:{parse:[],repliedUser:false}});
  return {kind:'sent',guildId:planned.channel.guildId,channelId:planned.channel.id,messageId:sent.id} as const;
}
