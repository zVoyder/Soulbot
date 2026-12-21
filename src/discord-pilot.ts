import {
  ChannelType, Client, Events, GatewayIntentBits, PermissionFlagsBits,
  MessageType, type ChatInputCommandInteraction, type Guild, type Message, type VoiceState,
} from 'discord.js';
import {
  AudioPlayerStatus, createAudioPlayer, createAudioResource, EndBehaviorType, entersState,
  joinVoiceChannel, NoSubscriberBehavior, StreamType, VoiceConnectionStatus,
  type AudioReceiveStream, type VoiceConnection,
} from '@discordjs/voice';
import type { Readable } from 'node:stream';
import {postToDiscord, type PostRequest, type TextDestination} from './discord-actions.ts';
import {acceptMention, type MentionTurn} from './discord-mentions.ts';

type Config = { token: string; ownerId: string; guildId: string; channels: Set<string> };
export type PilotSpeaker = Readonly<{ id: string; displayName: string; guildId: string; channelId: string }>;
export type PilotInput = {
  onSpeechStart?(speaker: PilotSpeaker): void;
  // Conversation-only callback, not an operator authorization.
  onMention?(turn: MentionTurn, signal: AbortSignal): Promise<string|undefined>;
  // Discord Opus packet, ephemeral. Consumers must not retain audio beyond the current turn.
  onPacket?(speaker: PilotSpeaker, opus: Buffer): void;
  onSpeechEnd?(speaker: PilotSpeaker, cancelled: boolean): void;
};
function configuration(env: NodeJS.ProcessEnv): Config {
  const valid = (value: string | undefined) => typeof value === 'string' && /^\d{17,20}$/.test(value);
  const token = env.DISCORD_BOT_TOKEN?.trim();
  const ownerId = env.DISCORD_OWNER_ID;
  const guildId = env.DISCORD_GUILD_ID;
  const channels = new Set((env.DISCORD_VOICE_CHANNEL_IDS ?? '').split(',').map(s => s.trim()).filter(Boolean));
  if (!token || !ownerId || !guildId || !valid(ownerId) || !valid(guildId)
    || !channels.size || [...channels].some(c => !valid(c))) {
    throw new Error('Configure DISCORD_BOT_TOKEN, DISCORD_OWNER_ID, DISCORD_GUILD_ID and DISCORD_VOICE_CHANNEL_IDS.');
  }
  return { token, ownerId, guildId, channels };
}

const commands = [
  { name: 'join', description: 'Join your approved voice channel (host only).' },
  { name: 'follow', description: 'Toggle follow in approved voice channels (host only).' },
  { name: 'leave', description: 'Leave the channel and turn off follow (host only).' },
  { name: 'voice-opt-in', description: 'Allow local processing of your voice for this session.' },
  { name: 'voice-opt-out', description: 'Stop processing your voice immediately.' },
];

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
  const mentionGuilds = new Set([config.guildId]);
  function mayReply(message:Message) {
    if(!message.inGuild()||!message.channel.isSendable()||message.channel.isThread()&&(message.channel.locked||message.channel.archived))return false;
    const bot=message.guild.members.me;
    const permission=message.channel.isThread()?PermissionFlagsBits.SendMessagesInThreads:PermissionFlagsBits.SendMessages;
    return !!bot&&!!message.channel.permissionsFor(bot)?.has([PermissionFlagsBits.ViewChannel,PermissionFlagsBits.ReadMessageHistory,permission]);
  }
  async function handleMention(message:Message) {
    const bot=client.user;
    if(closed||!input.onMention||!bot||message.guildId!==config.guildId||
       (message.type!==MessageType.Default&&message.type!==MessageType.Reply)||!message.mentions.users.has(bot.id))return;
    const turn=acceptMention(mentionGuilds,{botId:bot.id,guildId:message.guildId,channelId:message.channelId,
      authorId:message.author.id,messageId:message.id,authorIsBot:message.author.bot,isWebhook:!!message.webhookId,
      mentionIds:[bot.id],content:message.content,canReply:mayReply(message)});
    if(!turn)return;
    const key=`${turn.guildId}:${turn.channelId}:${turn.authorId}`;
    const prior=mentionSessions.get(key);
    if(!prior&&mentionSessions.size>=16)return;
    prior?.abort();
    const controller=new AbortController();
    mentionSessions.set(key,controller);
    const timeout=setTimeout(()=>controller.abort(),30_000);
    timeout.unref();
    try {
      const result=turn.text ? await input.onMention(turn,controller.signal) : 'What can I help with?';
      if(closed||controller.signal.aborted||mentionSessions.get(key)!==controller||!result?.trim()||!mayReply(message))return;
      await message.reply({content:result.trim().slice(0,2000),allowedMentions:{parse:[],repliedUser:false},failIfNotExists:true});
    } finally {
      clearTimeout(timeout);
      if(mentionSessions.get(key)===controller)mentionSessions.delete(key);
    }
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
    return live?.channelId === speaker.channelId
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
    if (closed || guild.id !== config.guildId || !config.channels.has(channelId)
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
    if (!commands.some(c => c.name === interaction.commandName)) return;
    if (!interaction.inCachedGuild() || interaction.guildId !== config.guildId) {
      await interaction.reply({ content: 'This server is not authorized.', flags: 'Ephemeral' });
      return;
    }
    const user = interaction.user.id;
    const guild = interaction.guild;
    const channelId = guild.voiceStates.cache.get(user)?.channelId ?? undefined;
    if (interaction.commandName === 'voice-opt-out') {
      forget(user);
      await interaction.reply({ content: 'Voice processing is off for you.', flags: 'Ephemeral' });
      return;
    }
    if (interaction.commandName === 'voice-opt-in') {
      if (!live || !channelId || channelId !== live.channelId || live.connection.state.status !== VoiceConnectionStatus.Ready) {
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
    if (closed || next.guild.id !== config.guildId || previous.channelId === next.channelId) return;
    forget(next.id);
    if (next.id === client.user?.id) {
      if (live && next.channelId !== live.channelId) leave();
      return;
    }
    if (next.id !== config.ownerId) return;
    if (next.channelId !== live?.channelId) leave();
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
  await client.login(config.token);
  try {
    const guild = await client.guilds.fetch(config.guildId);
    for (const command of commands) await guild.commands.create(command);
  } catch {
    leave();
    client.destroy();
    throw new Error('Cannot register the pilot commands on the allowed Discord server.');
  }

  return {
    // Call only for an explicitly addressed post request, never ambient speech.
    async postFromVoice(speaker: PilotSpeaker, request: PostRequest) {
      const session = live;
      if (closed || !session || speaker.id !== config.ownerId || !isPresent(speaker)) return {kind:'denied'} as const;
      const guild = session.guild;
      const owner = await guild.members.fetch(config.ownerId);
      const bot = guild.members.me;
      if (!bot || live !== session || !isPresent(speaker)) return {kind:'denied'} as const;
      const writable=(channel: NonNullable<ReturnType<typeof guild.channels.cache.get>>) => {
        if(channel.isThread()&&(channel.type===ChannelType.PrivateThread||channel.archived||channel.locked)) return false;
        const permission=channel.isThread()?PermissionFlagsBits.SendMessagesInThreads:PermissionFlagsBits.SendMessages;
        return [owner,bot].every(member=>channel.permissionsFor(member)?.has([PermissionFlagsBits.ViewChannel,permission]));
      };
      return postToDiscord(config.ownerId,new Set([config.guildId]),{actorId:speaker.id,guildId:guild.id},request, async ()=>{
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
        if(closed||live!==session||!isPresent(speaker)||!channel?.isSendable()||!writable(channel)) {
          throw new Error('Channel or permission changed before the message could be sent.');
        }
        return channel.send(message);
      });
    },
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

