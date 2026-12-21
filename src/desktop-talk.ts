export type ChatMessage = {role:'system'|'user'|'assistant';content:string};
export type TalkRuntime = {
  transcribe(wav:Uint8Array,signal:AbortSignal):Promise<string>;
  reply(messages:readonly ChatMessage[],signal:AbortSignal):Promise<string>;
  synthesize(text:string,signal:AbortSignal):Promise<Uint8Array>;
  close():void;
};
export type TalkStage = 'loading'|'transcribing'|'thinking'|'speaking'|'idle'|'error';
export type TalkStatus = {requestId:string;stage:TalkStage;message?:string};
type TurnMessage = {role:'user'|'assistant'; content:string};
const MAX_WAV=8*1024*1024;
const requestPattern=/^[A-Za-z0-9_-]{1,90}$/;
const utteranceLimit=8;

export function assertWav(input:unknown):Uint8Array {
  const view=input instanceof ArrayBuffer ? new Uint8Array(input) : input instanceof Uint8Array ? input : undefined;
  if(!view||view.byteLength<44||view.byteLength>MAX_WAV)throw Error('Invalid or oversized WAV');
  const bytes=new DataView(view.buffer,view.byteOffset,view.byteLength);
  if(bytes.getUint32(0)!==0x52494646||bytes.getUint32(8)!==0x57415645||bytes.getUint32(4,true)!==view.byteLength-8)throw Error('Invalid WAV header');
  let i=12, fmt=false, data=0, rate=0, block=0;
  while(i+8<=view.byteLength){
    const type=bytes.getUint32(i),size=bytes.getUint32(i+4,true);i+=8;
    if(i+size>view.byteLength)throw Error('Truncated WAV chunk');
    if(type===0x666d7420){
      if(fmt||size<16||bytes.getUint16(i,true)!==1)throw Error('Expected PCM WAV');
      const channels=bytes.getUint16(i+2,true), bits=bytes.getUint16(i+14,true);
      rate=bytes.getUint32(i+4,true);block=bytes.getUint16(i+12,true);
      if(![1,2].includes(channels)||bits!==16||rate<8000||rate>48000||block!==channels*2||bytes.getUint32(i+8,true)!==block*rate)throw Error('Unsupported WAV format');
      fmt=true;
    }
    if(type===0x64617461){
      if(!fmt||data||!size||size%block!==0||size/(rate*block)>45)throw Error('Invalid or oversized WAV audio');
      data=size;
    }
    i+=size+(size&1);
  }
  if(!fmt||!data||i!==view.byteLength)throw Error('Missing PCM audio');
  return view;
}

export class DesktopTalk {
  #makeRuntime:()=>TalkRuntime;
  #notify:(state:TalkStatus)=>void;
  #soul:()=>string;
  #runtime:TalkRuntime|undefined;
  #active:{id:string;abort:AbortController}|undefined;
  #recent:TurnMessage[]=[];
  #lastId:string|undefined;
  constructor(config:{runtime:()=>TalkRuntime; notify:(state:TalkStatus)=>void; soul?:()=>string}) {
    this.#makeRuntime=config.runtime;this.#notify=config.notify;
    this.#soul=config.soul??(()=> 'You are Soulbot, a helpful local voice companion. Answer the latest question concisely in the speaker’s language.');
  }
  async talk(request:{requestId:string;wav:unknown}) {
    if(!request||typeof request.requestId!=='string'||!requestPattern.test(request.requestId))throw Error('Invalid request ID');
    const wav=assertWav(request.wav);
    this.#active?.abort.abort();
    const id=request.requestId;
    const job={id,abort:new AbortController()};
    this.#active=job;
    this.#lastId=id;
    const signal=job.abort.signal;
    const verify=()=>{signal.throwIfAborted();if(this.#active!==job)throw new DOMException('Turn superseded','AbortError');};
    const stage=(stage:TalkStage,message?:string)=>{verify();this.#notify({requestId:id,stage,message});};
    try {
      if(!this.#runtime){stage('loading');this.#runtime=this.#makeRuntime();}
      const runtime=this.#runtime;
      stage('transcribing');
      const transcript=(await runtime.transcribe(wav,signal)).trim();
      verify();
      if(!transcript){stage('idle');return {transcript:'',reply:''};}
      stage('thinking',transcript);
      const inputText=transcript.slice(0,8000);
      const reply=(await runtime.reply([{role:'system',content:this.#soul().slice(0,8000)},...this.#recent,{role:'user',content:inputText}],signal)).trim().slice(0,1800);
      verify();
      if(!reply){stage('idle');return {transcript:inputText,reply:''};}
      stage('speaking');
      const audio=assertWav(await runtime.synthesize(reply,signal));
      verify();
      this.#recent=[...this.#recent,{role:'user' as const,content:inputText},{role:'assistant' as const,content:reply}].slice(-utteranceLimit);
      return {transcript:inputText,reply,wav:audio.buffer.slice(audio.byteOffset,audio.byteOffset+audio.byteLength)};
    } catch(error) {
      if(this.#active===job&&!signal.aborted){
        this.#notify({requestId:id,stage:'error'});
        this.#runtime?.close();this.#runtime=undefined;
      }
      throw error;
    } finally {if(this.#active===job)this.#active=undefined;}
  }
  interrupt(requestId:string) {
    if(requestId!==this.#active?.id)return;
    this.#active.abort.abort();
    this.#active=undefined;
  }
  stop(requestId?:string){
    if(requestId!==undefined&&requestId!==this.#lastId)return;
    const id=this.#lastId;this.#lastId=undefined;
    this.#active?.abort.abort();this.#active=undefined;
    this.#runtime?.close();this.#runtime=undefined;this.#recent=[];
    if(id)this.#notify({requestId:id,stage:'idle'});
  }
}
