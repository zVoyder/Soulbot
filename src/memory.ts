import {DatabaseSync} from 'node:sqlite';

export type MemoryScope = {personaId: string; guildId: string; discordUserId: string};
type MemoryRow = {id: string; fact: string; addedAt: number};
export class MemoryStore {
  #db: DatabaseSync;
  constructor(path: string) {
    this.#db=new DatabaseSync(path);
    this.#db.exec(`
      PRAGMA foreign_keys=ON;
      CREATE TABLE IF NOT EXISTS consent(guild TEXT, subject TEXT, PRIMARY KEY(guild,subject)) STRICT;
      CREATE TABLE IF NOT EXISTS memory(
        persona TEXT, guild TEXT, subject TEXT, id TEXT, fact TEXT, added_at INTEGER,
        PRIMARY KEY(persona,guild,subject,id),
        FOREIGN KEY(guild,subject) REFERENCES consent(guild,subject) ON DELETE CASCADE
      ) STRICT;
      CREATE TABLE IF NOT EXISTS character_continuity(
        persona TEXT, subject TEXT, PRIMARY KEY(persona,subject)
      ) STRICT;
      CREATE TABLE IF NOT EXISTS portable_memory(
        persona TEXT, origin_guild TEXT, subject TEXT, id TEXT, fact TEXT, added_at INTEGER,
        PRIMARY KEY(persona,subject,id),
        FOREIGN KEY(persona,subject) REFERENCES character_continuity(persona,subject) ON DELETE CASCADE,
        FOREIGN KEY(origin_guild,subject) REFERENCES consent(guild,subject) ON DELETE CASCADE
      ) STRICT;

    `);
  }
  // The trusted Discord adapter must derive the subject from the person issuing the consent command.
  consent(guild: string, subject: string, enabled: boolean) {
    if (!guild || !subject) throw new Error('Missing consent scope');
    if (enabled) this.#db.prepare('INSERT OR IGNORE INTO consent VALUES(?,?)').run(guild,subject);
    else this.#db.prepare('DELETE FROM consent WHERE guild=? AND subject=?').run(guild,subject);
  }
  remember(s: MemoryScope, id: string, fact: string, now=Date.now()) {
    const value=fact.trim();
    if (!s.personaId || !s.guildId || !s.discordUserId || !id || !value || value.length>1500) return false;
    return this.#db.prepare(`
      INSERT INTO memory(persona,guild,subject,id,fact,added_at)
      SELECT ?,?,?,?,?,? WHERE EXISTS(SELECT 1 FROM consent WHERE guild=? AND subject=?)
      ON CONFLICT(persona,guild,subject,id) DO UPDATE SET fact=excluded.fact,added_at=excluded.added_at
    `).run(s.personaId,s.guildId,s.discordUserId,id,value,now,s.guildId,s.discordUserId).changes>0;
  }
  list(s: MemoryScope): MemoryRow[] {
    return this.#db.prepare('SELECT id,fact,added_at AS addedAt FROM memory WHERE persona=? AND guild=? AND subject=? ORDER BY added_at DESC, id LIMIT 200')
      .all(s.personaId,s.guildId,s.discordUserId) as MemoryRow[];
  }
  // The trusted UI/adapter supplies the authenticated subject, never a model-generated identity.
  setCharacterContinuity(personaId:string, subject:string, enabled:boolean) {
    if(!personaId||!subject) throw new Error('Missing continuity scope');
    if(enabled) this.#db.prepare('INSERT OR IGNORE INTO character_continuity VALUES(?,?)').run(personaId,subject);
    else this.#db.prepare('DELETE FROM character_continuity WHERE persona=? AND subject=?').run(personaId,subject);
  }
  // Accept only an explicitly approved, public-safe personal fact. Do not copy guild history.
  rememberPortable(s:MemoryScope, id:string, fact:string, audience:'personal-approved'|'guild-only', now=Date.now()) {
    const value=fact.trim();
    if(audience!=='personal-approved'||!s.personaId||!s.guildId||!s.discordUserId||!id||!value||value.length>1500) return false;
    return this.#db.prepare(`
      INSERT INTO portable_memory(persona,origin_guild,subject,id,fact,added_at)
      SELECT ?,?,?,?,?,?
      WHERE EXISTS(SELECT 1 FROM consent WHERE guild=? AND subject=?)
         AND EXISTS(SELECT 1 FROM character_continuity WHERE persona=? AND subject=?)
      ON CONFLICT(persona,subject,id) DO NOTHING
    `).run(s.personaId,s.guildId,s.discordUserId,id,value,now,s.guildId,s.discordUserId,s.personaId,s.discordUserId).changes>0;
  }
  listPortable(personaId:string, requestingSubject:string):MemoryRow[] {
    return this.#db.prepare('SELECT id,fact,added_at AS addedAt FROM portable_memory WHERE persona=? AND subject=? ORDER BY added_at DESC, id LIMIT 200')
      .all(personaId,requestingSubject) as MemoryRow[];
  }
  conversationContext(scope:MemoryScope) {
    return {personal:this.listPortable(scope.personaId,scope.discordUserId), guildOnly:this.list(scope)};
  }
  close() {this.#db.close();}
}
