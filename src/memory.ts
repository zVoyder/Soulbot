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
  close() {this.#db.close();}
}
