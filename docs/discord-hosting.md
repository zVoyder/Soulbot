# Discord hosting and server isolation

Soulbot ships one shared Windows installer. Desktop Talk does not need a Discord account, application, or token. If an owner optionally connects Discord, use a bot application they control. Do not share a global Soulbot bot application or token between hosts. Separate owners may invite their own distinct bots into the same server; only an explicit mention of the exact Discord bot ID addresses that instance.

## Setup

1. Guide the owner to create an application/bot in the official Discord Developer Portal, or use one they already control. Do not automate portal credentials or create user-account bots.
2. Enter the bot token only in the local app, validate it without logging it, and save it with the platform credential store. Determine the real bot/application identity before enabling the connection. Do not bake tokens into the installer, transmit them to Soulbot services, or ask for them in chat.
3. Produce the bot's official Discord invite link with the smallest required scopes and permissions. An authorized server member chooses the server in Discord. Other members do not have to install Soulbot to mention the bot in that server.
4. Keep one active host per bot token in the initial setup; do not promise coordination between independent computers. Moving to a new PC requires stopping the old host and explicitly configuring or securely transferring the setup. Different tokens are independent.

## Multiple servers on one host

One bot identity may be invited to several servers. Represent settings by bot/application ID and guild ID, not by server name. Keep a separate owner-approved guild list with voice channel allowlists, optional per-server persona, permissions, and conversation state. Text mentions work in any accessible channel or thread of an enabled guild. Do not automatically start listening when invited to a new server.

Use the authenticated gateway's guild, channel, and author IDs. Runtime voice and conversation state must not leak between guilds; choose an explicit guild for actions originating from the Windows app if none is already selected. Never carry messages, memories, role actions, or channel lookups across servers by inference. Keep approved portable personal facts per character and subject Discord ID, with origin provenance and revocation. These can follow the same character between enabled servers; private source-guild context, channel history, actions, and permissions never cross guilds. Keep the local Windows identity separate unless deliberately linked. Apply an explicit capacity limit for concurrent live conversations so local CPU/GPU usage stays predictable; do not silently mix independent sessions.

The pilot must be reachable for text in all configured guilds regardless of host presence. One host process can use multiple guild contexts without duplicating a character or its storage. The current first-release plan permits a single active voice route per host until simultaneous audio routes are explicitly implemented and tested. The first release needs a multi-server connection test and an isolation test covering two independent bot identities in the same server.

[Official Discord bot setup](https://docs.discord.com/developers/bots/overview)
