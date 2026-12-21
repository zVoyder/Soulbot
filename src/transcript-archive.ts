import {DatabaseSync} from 'node:sqlite';

export type ArchiveScope={route:'windows'|'discord'; guildId:string; channelId:string};
export type ArchiveSegment={
  scope:ArchiveScope; sessionId:string; speakerId:string; speakerName:string;
  utteranceId:string; text:string; final:boolean; at:number;
};
type SearchResult={sessionId:string; speakerId:string; speakerName:string; utteranceId:string; text:string; at:number};
function validScope(s:ArchiveScope){return s.route==='discord'?!!s.guildId&&!!s.channelId:s.route==='windows'&&s.guildId===''&&!!s.channelId;}

export class TranscriptArchive {
  #db:DatabaseSync;
  constructor(dbPath:string){
    this.#db=new DatabaseSync(dbPath);
    this.#db.exec(`
      CREATE TABLE IF NOT EXISTS archive_opt_in(
        route TEXT,guild TEXT,channel TEXT,speaker TEXT, PRIMARY KEY(route,guild,channel,speaker)
      ) STRICT;
      CREATE TABLE IF NOT EXISTS archive_segment(
        id INTEGER PRIMARY KEY, route TEXT,guild TEXT,channel TEXT,session TEXT,speaker TEXT,speaker_name TEXT,
        utterance TEXT,caption TEXT,recorded_at INTEGER, UNIQUE(route,guild,channel,session,speaker,utterance)
      ) STRICT;
      CREATE INDEX IF NOT EXISTS archive_timeline ON archive_segment(route,guild,channel,recorded_at DESC);
      CREATE INDEX IF NOT EXISTS archive_by_speaker ON archive_segment(route,guild,channel,speaker,recorded_at DESC);
      CREATE VIRTUAL TABLE IF NOT EXISTS archive_search USING fts5(caption,content='archive_segment',content_rowid='id', tokenize='unicode61 remove_diacritics 2');
      CREATE TRIGGER IF NOT EXISTS archive_add AFTER INSERT ON archive_segment BEGIN
        INSERT INTO archive_search(rowid,caption) VALUES(new.id,new.caption);
      END;
      CREATE TRIGGER IF NOT EXISTS archive_delete AFTER DELETE ON archive_segment BEGIN
        INSERT INTO archive_search(archive_search,rowid,caption) VALUES('delete',old.id,old.caption);
      END;
    `);
  }
  // The trusted UI/transport verifies the subject gave separate permission to retain text.
  setOptIn(scope:ArchiveScope,speakerId:string,enabled:boolean){
    if(!validScope(scope)||!speakerId)throw new Error('Invalid archive scope');
    const parts=[scope.route,scope.guildId,scope.channelId,speakerId];
    if(enabled)this.#db.prepare('INSERT OR IGNORE INTO archive_opt_in VALUES(?,?,?,?)').run(...parts);
    else this.#db.prepare('DELETE FROM archive_opt_in WHERE route=? AND guild=? AND channel=? AND speaker=?').run(...parts);
  }
  add(row:ArchiveSegment){
    const {scope}=row,text=row.text.trim().slice(0,8000);
    if(!row.final||!validScope(scope)||!row.speakerId||!row.sessionId||!row.utteranceId||!text||!Number.isSafeInteger(row.at))return false;
    const {route,guildId,channelId}=scope;
    return this.#db.prepare(`
      INSERT INTO archive_segment(route,guild,channel,session,speaker,speaker_name,utterance,caption,recorded_at)
      SELECT ?,?,?,?,?,?,?,?,? WHERE EXISTS(SELECT 1 FROM archive_opt_in WHERE route=? AND guild=? AND channel=? AND speaker=?)
      ON CONFLICT(route,guild,channel,session,speaker,utterance) DO NOTHING
    `).run(route,guildId,channelId,row.sessionId,row.speakerId,row.speakerName,row.utteranceId,text,row.at,route,guildId,channelId,row.speakerId).changes>0;
  }
  search(scope:ArchiveScope,{query='',speakerId='',limit=100,before,after}:{query?:string;speakerId?:string;limit?:number;before?:number;after?:number}={}):SearchResult[]{
    if(!validScope(scope))return [];
    const words=(query.match(/[\p{L}\p{M}\p{N}]+/gu)??[]).slice(0,16).map(w=>'"'+w.slice(0,64)+'"').join(' AND ');
    if(query.trim()&&!words)return [];
    const safeLimit=Number.isSafeInteger(limit)?Math.max(1,Math.min(limit,200)):100;
    const maxTime=typeof before==='number'&&Number.isSafeInteger(before)?before:Number.MAX_SAFE_INTEGER;
    const minTime=typeof after==='number'&&Number.isSafeInteger(after)?after:Number.MIN_SAFE_INTEGER;
    const from=words?'archive_search JOIN archive_segment s ON s.id=archive_search.rowid':'archive_segment s';
    return this.#db.prepare(`SELECT s.session AS sessionId,s.speaker AS speakerId,s.speaker_name AS speakerName,s.utterance AS utteranceId,s.caption AS text,s.recorded_at AS at
      FROM ${from} WHERE ${words?'archive_search MATCH ? AND ':''} s.route=? AND s.guild=? AND s.channel=?
      AND (?='' OR s.speaker=?) AND s.recorded_at>=? AND s.recorded_at<?
      ORDER BY s.recorded_at DESC,s.id DESC LIMIT ?`)
      .all(...(words?[words]:[]),scope.route,scope.guildId,scope.channelId,speakerId,speakerId,minTime,maxTime,safeLimit) as SearchResult[];
  }
  deleteSpeaker(scope:ArchiveScope,speakerId:string){
    if(!validScope(scope)||!speakerId)return 0;
    return this.#db.prepare('DELETE FROM archive_segment WHERE route=? AND guild=? AND channel=? AND speaker=?')
      .run(scope.route,scope.guildId,scope.channelId,speakerId).changes;
  }
  close(){this.#db.close();}
}
