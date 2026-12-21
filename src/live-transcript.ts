export type TranscriptSource =
  | {kind:'windows'; sessionId:string}
  | {kind:'discord'; sessionId:string; guildId:string; channelId:string; guildName:string; channelName:string};
type Speaker = {id:string; name:string};
type Segment = {source:TranscriptSource; speaker:Speaker; id:string; text:string; final:boolean; at:number};
type Session = {source:TranscriptSource; speakers:Map<string,Speaker>; rows:Map<string,Segment>};

/** Ephemeral UI state; it has no storage or memory write path. */
export class LiveTranscript {
  #sessions = new Map<string,Session>();
  #clock:()=>number;
  #ttl:number;
  #capacity:number;
  constructor({clock=Date.now,ttlMs=5*60_000,capacity=120}:{clock?:()=>number;ttlMs?:number;capacity?:number}={}){
    this.#clock=clock;this.#ttl=ttlMs;this.#capacity=capacity;
  }
  open(source:TranscriptSource) {
    if(!source.sessionId||this.#sessions.has(source.sessionId)) return false;
    this.#sessions.set(source.sessionId,{source:{...source},speakers:new Map(),rows:new Map()});
    return true;
  }
  // The trusted transport flips this only after verified mic/Discord voice consent.
  authorize(sessionId:string,speaker:Speaker,enabled:boolean){
    const session=this.#sessions.get(sessionId);
    if(!session||!speaker.id)return;
    if(enabled){session.speakers.set(speaker.id,{...speaker});return;}
    session.speakers.delete(speaker.id);
    for(const [key,row] of session.rows) if(row.speaker.id===speaker.id) session.rows.delete(key);
  }
  update(sessionId:string,speakerId:string,id:string,value:string,final=false){
    const session=this.#sessions.get(sessionId), speaker=session?.speakers.get(speakerId),text=value.trim().slice(0,2000);
    if(!session||!speaker||!id||!text)return false;
    const key=JSON.stringify([speakerId,id]);
    this.#expire();
    if(session.rows.get(key)?.final)return false;
    session.rows.set(key,{source:session.source,speaker,id,text,final,at:this.#clock()});
    while(session.rows.size>this.#capacity){
      const oldest=session.rows.keys().next().value;
      if(oldest===undefined)break;
      session.rows.delete(oldest);
    }
    return true;
  }
  snapshot(sessionId?:string):Segment[]{
    this.#expire();
    return [...this.#sessions.values()].filter(s=>!sessionId||s.source.sessionId===sessionId)
      .flatMap(session=>[...session.rows.values()])
      .sort((a,b)=>a.at-b.at)
      .map(row=>({...row,source:{...row.source},speaker:{...row.speaker}}));
  }
  close(sessionId:string) {this.#sessions.delete(sessionId);}
  #expire() {
    const cutoff=this.#clock()-this.#ttl;
    for(const session of this.#sessions.values())for(const [id,row] of session.rows)if(row.at<=cutoff)session.rows.delete(id);
  }
}
