import {
  ChannelType, Client, Events, GatewayIntentBits, PermissionFlagsBits,
  MessageType, ApplicationCommandOptionType, type ChatInputCommandInteraction, type Guild, type Message, type VoiceState,
} from 'discord.js';
import {
  AudioPlayerStatus, createAudioPlayer, createAudioResource, EndBehaviorType, entersState,
  joinVoiceChannel, NoSubscriberBehavior, StreamType, VoiceConnectionStatus,
  type AudioReceiveStream, type VoiceConnection,
} from '@discordjs/voice';
import type { Readable } from 'node:stream';
import {postToDiscord, type PostRequest, type TextDestination} from './discord-actions.ts';
import {acceptMention, type MentionTurn} from './discord-mentions.ts';

type Config = { token: string; ownerId: string; guildIds: ReadonlySet<string>; channels: Set<string> };
export type PilotSpeaker = Readonly<{ id: string; displayName: string; guildId: string; channelId: string }>;
export type PilotTextActions = {
  // Consumers may call this capability only for an explicitly authorized post request.
  postToCurrentGuild(request: PostRequest): ReturnType<typeof postToDiscord>;
};
export type PilotInput = {
  onSpeechStart?(speaker: PilotSpeaker): void;
  // Conversation-only callback, not an operator authorization.
  onMention?(turn: MentionTurn, signal: AbortSignal, actions: PilotTextActions): Promise<string|undefined>;
  // Discord Opus packet, ephemeral. Consumers must not retain audio beyond the current turn.
  onPacket?(speaker: PilotSpeaker, opus: Buffer): void;
  onSpeechEnd?(speaker: PilotSpeaker, cancelled: boolean): void;
};
function configuration(env: NodeJS.ProcessEnv): Config {
  const valid = (value: string | undefined) => typeof value === 'string' && /^\d{17,20}$/.test(value);
  const token = env.DISCORD_BOT_TOKEN?.trim();
  const ownerId = env.DISCORD_OWNER_ID;
  const guildIds = new Set([env.DISCORD_GUILD_ID, ...(env.DISCORD_GUILD_IDS ?? '').split(',')]
    .map(id => (id ?? '').trim()).filter(Boolean));
  const channels = new Set((env.DISCORD_VOICE_CHANNEL_IDS ?? '').split(',').map(s => s.trim()).filter(Boolean));
  if (!token || !ownerId || !valid(ownerId) || !guildIds.size
    || [...guildIds].some(id => !valid(id)) || [...channels].some(c => !valid(c))) {
    throw new Error('Configure DISCORD_BOT_TOKEN, DISCORD_OWNER_ID and DISCORD_GUILD_IDS; DISCORD_VOICE_CHANNEL_IDS optionally enables voice.');
  }
  return { token, ownerId, guildIds, channels };
}

const commands = [
  { name: 'join', description: 'Join your approved voice channel (host only).' },
  { name: 'follow', description: 'Toggle follow in approved voice channels (host only).' },
  { name: 'leave', description: 'Leave the channel and turn off follow (host only).' },
  { name: 'voice-opt-in', description: 'Allow local processing of your voice for this session.' },
  { name: 'voice-opt-out', description: 'Stop processing your voice immediately.' },
];
const askCommand = {
  name: 'ask', description: 'Ask the active character from this server.',
  options: [{name:'prompt', type:ApplicationCommandOptionType.String as const, description:'Your message', required:true, maxLength:2000}],
};

export async function startDiscordPilot(input: PilotInput = {}, env = process.env) {
  const config = configuration(env);
  const client = new Client({ intents: [GatewayIntentBits.Guilds, GatewayIntentBits.GuildVoiceStates, ...(input.onMention ? [GatewayIntentBits.GuildMessages] : [])] });
  const player = createAudioPlayer({ behaviors: { noSubscriber: NoSubscriberBehavior.Stop } });
  const consent = new Map<string, PilotSpeaker>();
  const streams = new Map<string, { stream: AudioReceiveStream; finish(cancelled: boolean): void }>();
  let live: { connection: VoiceConnection; guild: Guild; channelId: string } | undefined;
  let follow = false;
  let queue = Promise.resolve();
  let closed = false;
  const mentionSessions = new Map<string,AbortController>();
  const configuredCommands = input.onMention ? [...commands, askCommand] : commands;
  const commandRegistration = new Map<string, 'ready' | 'failed'>();
  async function registerCommands(guild:Guild) {
    try {
      for (const command of configuredCommands) {
        if (closed) return;
        await guild.commands.create(command);
      }
      commandRegistration.set(guild.id, 'ready');
    } catch { commandRegistration.set(guild.id, 'failed'); }
  }

  async function postInGuild(guild: Guild, actorId:string, request:PostRequest, canContinue:()=>boolean) {
    if (closed || !config.guildIds.has(guild.id) || actorId !== config.ownerId || !canContinue()) return {kind:'denied'} as const;
    const owner = await guild.members.fetch({user:actorId,force:true});
    const bot = guild.members.me;
    if (!bot || !canContinue()) return {kind:'denied'} as const;
    const writable=(channel: NonNullable<ReturnType<typeof guild.channels.cache.get>>) => {
      if(channel.isThread()&&(channel.type===ChannelType.PrivateThread||channel.archived||channel.locked)) return false;
      const permission=channel.isThread()?PermissionFlagsBits.SendMessagesInThreads:PermissionFlagsBits.SendMessages;
      return [owner,bot].every(member=>channel.permissionsFor(member)?.has([PermissionFlagsBits.ViewChannel,permission]));
    };
    return postToDiscord(config.ownerId,config.guildIds,{actorId,guildId:guild.id},request, async ()=>{
      await guild.channels.fetch();
      const channels:TextDestination[]=[];
      for (const channel of guild.channels.cache.values()) {
        const kind = channel.type===ChannelType.GuildText ? 'text'
          : channel.type===ChannelType.GuildAnnouncement ? 'announcement'
          : channel.type===ChannelType.PublicThread || channel.type===ChannelType.AnnouncementThread ? 'thread' : 'unavailable';
        if(kind==='unavailable') continue;
        const readable=[owner,bot].every(member=>channel.permissionsFor(member)?.has(PermissionFlagsBits.ViewChannel));
        channels.push({guildId:guild.id,id:channel.id,name:channel.name,kind,readable,writable:writable(channel)});
      }
      return channels;
    },async(channelId,message)=>{
      const channel=await guild.channels.fetch(channelId,{force:true});
      if(closed||!canContinue()||!channel?.isSendable()||!writable(channel)) {
        throw new Error('Channel or permission changed before the message could be sent.');
      }
      return channel.send(message);
    });
  }

  async function dispatchText(turn:MentionTurn, guild:Guild, deliver:(result:string)=>Promise<unknown>) {
    if (closed || !input.onMention || guild.id!==turn.guildId || !config.guildIds.has(guild.id)) return;
    const actorId=turn.authorId;
    const key=[turn.guildId,turn.channelId,actorId].join(':');
    const prior=mentionSessions.get(key);
    if(!prior&&mentionSessions.size>=16) return;
    prior?.abort();
    const controller=new AbortController();
    mentionSessions.set(key,controller);
    const current=()=>!closed&&!controller.signal.aborted&&mentionSessions.get(key)===controller;
    const timeout=setTimeout(()=>controller.abort(),30_000);
    timeout.unref();
    try {
      const cancelled=new Promise<undefined>(resolve=>{
        controller.signal.addEventListener('abort',()=>resolve(undefined),{once:true});
      });
      const result=turn.text ? await Promise.race([
        input.onMention(Object.freeze({...turn}),controller.signal,{
          postToCurrentGuild:request=>postInGuild(guild,actorId,request,current),
        }),
        cancelled,
      ]) : 'What can I help with?';
      if(!current()||!result?.trim())return;
      await deliver(result.trim().slice(0,2000));
    } finally {
      clearTimeout(timeout);
      if(mentionSessions.get(key)===controller)mentionSessions.delete(key);
    }
  }
  function mayReply(message:Message) {
    if(!message.inGuild()||!message.channel.isSendable()||message.channel.isThread()&&(message.channel.locked||message.channel.archived))return false;
    const bot=message.guild.members.me;
    const permission=message.channel.isThread()?PermissionFlagsBits.SendMessagesInThreads:PermissionFlagsBits.SendMessages;
    return !!bot&&!!message.channel.permissionsFor(bot)?.has([PermissionFlagsBits.ViewChannel,PermissionFlagsBits.ReadMessageHistory,permission]);
  }
  async function handleMention(message:Message) {
    const bot=client.user;
    if(closed||!input.onMention||!bot||!message.inGuild()||!config.guildIds.has(message.guildId)||
       (message.type!==MessageType.Default&&message.type!==MessageType.Reply)||!message.mentions.users.has(bot.id))return;
    const turn=acceptMention(config.guildIds,{botId:bot.id,guildId:message.guildId,channelId:message.channelId,
      authorId:message.author.id,messageId:message.id,authorIsBot:message.author.bot,isWebhook:!!message.webhookId,
      mentionIds:[bot.id],content:message.content,canReply:mayReply(message)});
    if(!turn)return;
    await dispatchText(turn,message.guild,result=>{
      if(!mayReply(message))return Promise.resolve();
      return message.reply({content:result,allowedMentions:{parse:[],repliedUser:false},failIfNotExists:true});
    });
  }

  function forget(id: string) {
    consent.delete(id);
    const active = streams.get(id);
    active?.finish(true);
    active?.stream.destroy();
  }
  function leave() {
    const prior = live;
    live = undefined;
    for (const id of [...consent.keys()]) forget(id);
    consent.clear();
    player.stop(true);
    if (prior && prior.connection.state.status !== VoiceConnectionStatus.Destroyed) prior.connection.destroy();
  }
  function isPresent(speaker: PilotSpeaker) {
    return live?.guild.id === speaker.guildId && live.channelId === speaker.channelId
      && live.connection.state.status === VoiceConnectionStatus.Ready
      && live.guild.voiceStates.cache.get(speaker.id)?.channelId === speaker.channelId
      && consent.get(speaker.id) === speaker;
  }
  function attachSpeaker(connection: VoiceConnection, id: string) {
    const speaker = consent.get(id);
    if (live?.connection !== connection || !speaker || !isPresent(speaker) || streams.has(id)) return;
    if (!input.onPacket && !input.onSpeechStart && !input.onSpeechEnd) return;
    const stream = connection.receiver.subscribe(id, {
      end: { behavior: EndBehaviorType.AfterSilence, duration: 500 },
    });
    let started = false;
    let finished = false;
    let timer: ReturnType<typeof setTimeout>;
    const finish = (cancelled: boolean) => {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      if (streams.get(id)?.stream === stream) streams.delete(id);
      if (started) { try { input.onSpeechEnd?.(speaker, cancelled); } catch { /* isolate consumer */ } }
    };
    timer = setTimeout(() => { finish(true); stream.destroy(); }, 30_000);
    timer.unref();
    streams.set(id, { stream, finish });
    stream.on('error', () => finish(true));
    stream.on('end', () => finish(!isPresent(speaker)));
    stream.on('close', () => finish(true));
    stream.on('data', (opus: Buffer) => {
      if (!isPresent(speaker)) { finish(true); stream.destroy(); return; }
      try {
        if (!started) { started = true; input.onSpeechStart?.(speaker); }
        if (isPresent(speaker)) input.onPacket?.(speaker, opus);
      } catch { finish(true); stream.destroy(); }
    });
  }

  async function join(guild: Guild, channelId: string) {
    const channel = guild.channels.cache.get(channelId);
    const canJoin = guild.members.me && channel?.permissionsFor(guild.members.me)?.has([
      PermissionFlagsBits.ViewChannel, PermissionFlagsBits.Connect, PermissionFlagsBits.Speak,
    ]);
    if (closed || !config.guildIds.has(guild.id) || !config.channels.has(channelId)
      || channel?.type !== ChannelType.GuildVoice || !canJoin
      || guild.voiceStates.cache.get(config.ownerId)?.channelId !== channelId) return false;
    if (live?.channelId === channelId && live.connection.state.status === VoiceConnectionStatus.Ready) return true;
    leave();
    const connection = joinVoiceChannel({
      guildId: guild.id, channelId, adapterCreator: guild.voiceAdapterCreator, selfDeaf: false, selfMute: false,
    });
    live = { connection, guild, channelId };
    connection.on('error', () => { if (live?.connection === connection) leave(); });
    connection.on(VoiceConnectionStatus.Disconnected, () => { if (live?.connection === connection) leave(); });
    connection.receiver.speaking.on('start', id => attachSpeaker(connection, id));
    try {
      await entersState(connection, VoiceConnectionStatus.Ready, 10_000);
      if (closed || live?.connection !== connection || guild.voiceStates.cache.get(config.ownerId)?.channelId !== channelId) {
        if (live?.connection === connection) leave();
        return false;
      }
      connection.subscribe(player);
      return true;
    } catch { if (live?.connection === connection) leave(); return false; }
  }

  function run(action: () => Promise<void>) {
    queue = queue.then(async () => { if (!closed) await action(); }).catch(() => undefined);
  }
  async function handle(interaction: ChatInputCommandInteraction) {
    if (!configuredCommands.some(c => c.name === interaction.commandName)) return;
    if (!interaction.inCachedGuild() || !config.guildIds.has(interaction.guildId)) {
      await interaction.reply({ content: 'This server is not authorized.', flags: 'Ephemeral' });
      return;
    }
    const user = interaction.user.id;
    const guild = interaction.guild;
    if (interaction.commandName === 'ask') {
      const request=interaction.options.getString('prompt',true).trim();
      await interaction.deferReply();
      let responded=false;
      try {
        await dispatchText({guildId:guild.id, channelId:interaction.channelId, authorId:user,
          messageId:interaction.id,text:request},guild,async content=>{
          await interaction.editReply({content,allowedMentions:{parse:[],repliedUser:false}});
          responded=true;
        });
      } catch { /* Do not leak local model/runtime errors into Discord. */ }
      if (!responded) await interaction.editReply({
        content:'No reply is available for this request.',allowedMentions:{parse:[],repliedUser:false},
      });
      return;
    }
    const channelId = guild.voiceStates.cache.get(user)?.channelId ?? undefined;
    if (interaction.commandName === 'voice-opt-out') {
      if(live?.guild.id===guild.id) forget(user);
      await interaction.reply({ content: 'Voice processing is off for you.', flags: 'Ephemeral' });
      return;
    }
    if (interaction.commandName === 'voice-opt-in') {
      if (!live || live.guild.id!==guild.id || !channelId || channelId !== live.channelId || live.connection.state.status !== VoiceConnectionStatus.Ready) {
        await interaction.reply({ content: 'We are not in the same active voice channel.', flags: 'Ephemeral' });
        return;
      }
      if (!consent.has(user)) consent.set(user, Object.freeze({ id: user, channelId, guildId: guild.id,
        displayName: interaction.member.displayName }));
      await interaction.reply({ content: 'Opt-in applies to this session only. The pilot does not record audio to disk. Use /voice-opt-out to revoke it.', flags: 'Ephemeral' });
      return;
    }
    if (user !== config.ownerId) {
      await interaction.reply({ content: 'This command is restricted to the host.', flags: 'Ephemeral' });
      return;
    }
    if (interaction.commandName === 'leave') {
      follow = false;
      leave();
      await interaction.reply({ content: 'Disconnected; follow is off.', flags: 'Ephemeral' });
      return;
    }
    await interaction.deferReply({ flags: 'Ephemeral' });
    run(async () => {
      if (interaction.commandName === 'follow') {
        follow = !follow;
        if (!follow) { await interaction.editReply('Follow is off.'); return; }
      }
      const entered = channelId !== undefined && await join(guild, channelId);
      await interaction.editReply(entered
        ? (follow ? 'Connected; follow is limited to approved channels.' : 'Connected. Use /voice-opt-in to allow voice processing.')
        : (follow ? 'Follow is on; waiting for an approved channel.' : 'Could not connect. Check the channel and permissions.'));
    });
  }

  function onVoiceState(previous: VoiceState, next: VoiceState) {
    if (closed || !config.guildIds.has(next.guild.id) || previous.channelId === next.channelId) return;
    const affectsLive=live?.guild.id===next.guild.id;
    if (affectsLive) forget(next.id);
    if (next.id === client.user?.id) {
      if (affectsLive && next.channelId !== live?.channelId) leave();
      return;
    }
    if (next.id !== config.ownerId) return;
    if (affectsLive && next.channelId !== live?.channelId) leave();
    const target = next.channelId;
    if (follow && target && config.channels.has(target)) run(async () => {
      if (follow) await join(next.guild, target);
    });
  }

  if(input.onMention) client.on(Events.MessageCreate, message=>{void handleMention(message).catch(()=>undefined);});
  client.on(Events.InteractionCreate, it => {
    if (it.isChatInputCommand()) void handle(it).catch(() => undefined);
  });
  client.on(Events.VoiceStateUpdate, onVoiceState);
  player.on('error', () => { player.stop(true); });
  // A missing installation/permission in one configured guild must not disable the other servers.
  client.on(Events.GuildCreate,guild=>{
    if(!closed&&config.guildIds.has(guild.id)) void registerCommands(guild);
  });
  await client.login(config.token);
  await Promise.all([...config.guildIds].map(async id=>{
    try { await registerCommands(await client.guilds.fetch(id)); }
    catch { commandRegistration.set(id,'failed'); }
  }));

  return {
    // Call only for an explicitly addressed post request, never ambient speech.
    async postFromVoice(speaker: PilotSpeaker, request: PostRequest) {
      const session = live;
      if (closed || !session || speaker.id !== config.ownerId || !isPresent(speaker)) return {kind:'denied'} as const;
      return postInGuild(session.guild,speaker.id,request,()=>live===session&&isPresent(speaker));
    },
    commandRegistration() { return new Map(commandRegistration); },
    playOpus(packets: Readable) {
      if (closed || live?.connection.state.status !== VoiceConnectionStatus.Ready) { packets.destroy(); return false; }
      player.play(createAudioResource(packets, { inputType: StreamType.Opus }));
      return true;
    },
    pause() { if (player.state.status === AudioPlayerStatus.Playing) player.pause(); },
    resume() { if (player.state.status === AudioPlayerStatus.Paused) player.unpause(); },
    stop() { player.stop(true); },
    close() { closed = true; follow = false; for(const job of mentionSessions.values()) job.abort(); mentionSessions.clear(); leave(); client.destroy(); },
  };
}

