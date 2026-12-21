import {spawn, type ChildProcess, type SpawnOptions} from 'node:child_process';
import {randomBytes} from 'node:crypto';
import {constants} from 'node:fs';
import {access, mkdtemp, open, rm, stat, writeFile} from 'node:fs/promises';
import {createServer} from 'node:net';
import {tmpdir} from 'node:os';
import {isAbsolute, join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';

export type ChatMessage = {role:'system'|'user'|'assistant';content:string};
export type LocalRuntimeConfig = {
  whisper:{executable:string;model:string;language?:string};
  llama:{executable:string;model:string;modelId:string;port?:number;contextSize?:number;thinking?:boolean};
  piper:{executable:string;model:string;config?:string;driver?:'cli'|'python-module'};
};
type Spawn = (executable:string,args:string[],options:SpawnOptions)=>ChildProcess;
const maxWaveBytes = 32 * 1024 * 1024;
const maxReplyBytes = 256 * 1024;

function wavHeader(data: Uint8Array) {
  const b = Buffer.from(data.buffer,data.byteOffset,data.byteLength);
  if (b.length<44||b.length>maxWaveBytes||b.toString('ascii',0,4)!=='RIFF'||b.toString('ascii',8,12)!=='WAVE'||
      b.readUInt32LE(4)!==b.length-8) throw new Error('Expected a complete RIFF/WAVE file of at most 32 MiB.');
}
function bounded(signal: AbortSignal|undefined, lifetime: AbortSignal, ms: number) {
  return AbortSignal.any([lifetime, AbortSignal.timeout(ms), ...(signal?[signal]:[])]);
}
async function file(path: string, label: string, executable=false) {
  if(typeof path!=='string'||!isAbsolute(path)||path.includes('\0')) throw new Error(label+' must be an absolute local file path.');
  if(process.platform==='win32' && (path.startsWith('\\\\') || path.startsWith('//'))) throw new Error(label+' must not be a network path.');
  try {
    if(!(await stat(path)).isFile()) throw new Error('not a file');
    await access(path, executable&&process.platform!=='win32' ? constants.X_OK : constants.R_OK);
  } catch { throw new Error(label+' is missing or inaccessible. Check your local engine and model settings.'); }
}
async function openPort(port=0): Promise<number> {
  const server=createServer();
  try {
    await new Promise<void>((ok,fail)=>{server.once('error',fail);server.listen(port,'127.0.0.1',ok);});
    const address=server.address();
    if(!address||typeof address==='string') throw new Error('No loopback port available for llama-server.');
    return address.port;
  } finally {server.close();}
}
function runtimeEnv(): NodeJS.ProcessEnv {
  // Inference children never inherit Discord tokens, HTTP proxies, or engine tool/tunnel flags.
  const allowed=new Set(['PATH','PATHEXT','SYSTEMROOT','WINDIR','SYSTEMDRIVE','COMSPEC','HOME','USERPROFILE','APPDATA','LOCALAPPDATA','PROGRAMDATA','PROGRAMFILES','PROGRAMFILES(X86)','TEMP','TMP','TMPDIR','LANG','LC_ALL','LD_LIBRARY_PATH','DYLD_LIBRARY_PATH','CUDA_PATH','CUDA_VISIBLE_DEVICES','HIP_VISIBLE_DEVICES','ROCR_VISIBLE_DEVICES','GPU_DEVICE_ORDINAL']);
  return Object.fromEntries(Object.entries(process.env).filter(([name])=>allowed.has(name.toUpperCase())));
}
function wait<T>(promise:Promise<T>, signal:AbortSignal):Promise<T> {
  signal.throwIfAborted();
  return new Promise((ok,fail)=>{
    const aborted=()=>fail(signal.reason);
    signal.addEventListener('abort',aborted,{once:true});
    promise.then(value=>{signal.removeEventListener('abort',aborted);ok(value);},err=>{signal.removeEventListener('abort',aborted);fail(err);});
  });
}
async function temporary<T>(run:(dir:string)=>Promise<T>) {
  const dir=await mkdtemp(join(tmpdir(),'soulbot-audio-'));
  try {return await run(dir);}finally {await rm(dir,{recursive:true,force:true});}
}
async function readLimited(path:string, max:number) {
  const handle=await open(path,'r');
  try {
    if((await handle.stat()).size>max) throw new Error('Local engine output exceeds its size limit.');
    const bytes=Buffer.allocUnsafe(max+1);
    let used=0;
    while(used<bytes.length){
      const {bytesRead}=await handle.read(bytes,used,bytes.length-used,used);
      if(!bytesRead) break;
      used+=bytesRead;
    }
    if(used>max) throw new Error('Local engine output exceeds its size limit.');
    return bytes.subarray(0,used);
  } finally {await handle.close();}
}
async function jsonLimited(response:Response) {
  const reader=response.body?.getReader();
  if(!reader) throw new Error('llama-server returned an empty body.');
  let count=0;const chunks: Uint8Array[]=[];
  try {
    for(;;){
      const {done,value}=await reader.read();
      if(done) break;
      count+=value.length;
      if(count>maxReplyBytes) throw new Error('llama-server response too large.');
      chunks.push(value);
    }
    return JSON.parse(Buffer.concat(chunks).toString('utf8'));
  } finally {await reader.cancel().catch(()=>{});}
}

export class LocalRuntime {
  readonly #life=new AbortController();
  readonly #spawn:Spawn;
  readonly #config:LocalRuntimeConfig;
  #server?: Promise<{base:string; key:string}>;
  constructor(config:LocalRuntimeConfig, deps?:{spawn?:Spawn}) {
    this.#config={whisper:{...config.whisper},llama:{...config.llama},piper:{...config.piper}};
    this.#spawn=deps?.spawn??spawn;
  }
  close():void {this.#life.abort(new Error('Local runtime closed.'));}

  async transcribe(wav:Uint8Array, signal?:AbortSignal):Promise<string> {
    const stop=bounded(signal,this.#life.signal,120_000);
    stop.throwIfAborted();
    wavHeader(wav);
    const {executable,model,language='auto'}=this.#config.whisper;
    if(!/^(?:auto|[a-z]{2,3})$/u.test(language)) throw new Error('Invalid Whisper language code.');
    await Promise.all([file(executable,'whisper-cli executable',true),file(model,'Whisper model')]);
    return temporary(async dir=>{
      stop.throwIfAborted();
      const input=join(dir,'input.wav'), output=join(dir,'transcription');
      await writeFile(input,wav,{mode:0o600,signal:stop});
      await this.#run('whisper-cli',executable,['-m',model,'-f',input,'-l',language,'-otxt','-of',output,'-nt','-np'],stop);
      stop.throwIfAborted();
      const result=(await readLimited(output+'.txt',maxReplyBytes)).toString('utf8').trim();
      stop.throwIfAborted();return result;
    });
  }

  async synthesize(text:string,signal?:AbortSignal):Promise<Uint8Array> {
    const stop=bounded(signal,this.#life.signal,75_000);
    stop.throwIfAborted();
    const clean=text.trim();
    if(!clean||clean.length>8000||clean.includes('\0')) throw new Error('Piper requires 1–8,000 characters of text.');
    const {executable,model,config,driver}=this.#config.piper;
    if(driver!==undefined&&driver!=='cli'&&driver!=='python-module')throw new Error('Unsupported Piper driver.');
    await Promise.all([file(executable,'Piper executable',true),file(model,'Piper voice'),...(config?[file(config,'Piper voice configuration')]:[])]);
    return temporary(async dir=>{
      const output=join(dir,'speech.wav');
      const args=[...(driver==='python-module'?['-m','piper_tts']:[]),'-m',model,'-f',output,...(config?['-c',config]:[])];
      await this.#run('Piper',executable,args,stop,clean.replace(/[\r\n]+/gu,' ')+'\n');
      stop.throwIfAborted();
      const wav=await readLimited(output,maxWaveBytes);
      wavHeader(wav);
      stop.throwIfAborted();return wav;
    });
  }

  async reply(messages:readonly ChatMessage[],signal?:AbortSignal):Promise<string> {
    const stop=bounded(signal,this.#life.signal,120_000);
    stop.throwIfAborted();
    if(!messages.length||messages.length>64||messages.some(m=>!['system','user','assistant'].includes(m.role)||
      typeof m.content!=='string'||m.content.length>32768)) throw new Error('Invalid llama-server message list.');
    if(messages.reduce((n,m)=>n+m.content.length,0)>131072) throw new Error('llama-server message text exceeds its size limit.');
    if(!this.#server){
      const starting=this.#startServer();
      this.#server=starting;
      void starting.catch(()=>{if(this.#server===starting)this.#server=undefined;});
    }
    const {base,key}=await wait(this.#server,stop);
    let response:Response, body:unknown;
    try {
      response=await fetch(base+'/v1/chat/completions',{method:'POST',headers:{Authorization:'Bearer '+key,'Content-Type':'application/json'},
        body:JSON.stringify({model:this.#config.llama.modelId,messages,stream:false,max_tokens:512,
          chat_template_kwargs:{enable_thinking:this.#config.llama.thinking===true}}),redirect:'error',signal:stop});
      if(!response.ok){await response.body?.cancel().catch(()=>{});throw new Error('llama-server returned HTTP '+response.status+'.');}
      body=await jsonLimited(response);
    } catch (e) {
      stop.throwIfAborted();
      if(e instanceof Error&&e.message.startsWith('llama-server returned HTTP ')) throw e;
      throw new Error('Unable to complete inference on the local llama-server.');
    }
    stop.throwIfAborted();
    const answer=(body as {choices?:{message?:{content?:unknown}}[]})?.choices?.[0]?.message?.content;
    if(typeof answer!=='string'||!answer.trim()) throw new Error('llama-server returned no text response.');
    return answer.trim();
  }

  async #startServer() {
    const lifetime=this.#life.signal;
    const {executable,model,modelId,port,contextSize=4096}=this.#config.llama;
    if(!modelId.trim()||modelId.length>128||!/^[a-z0-9][a-z0-9._:/-]*$/iu.test(modelId))throw new Error('Invalid llama model identifier.');
    if(!Number.isInteger(contextSize)||contextSize<512||contextSize>131072)throw new Error('Invalid llama context size.');
    if(port!==undefined&&(!Number.isInteger(port)||port<1024||port>65535))throw new Error('Invalid llama loopback port.');
    await Promise.all([file(executable,'llama-server executable',true),file(model,'GGUF model')]);
    lifetime.throwIfAborted();
    const selectedPort=await openPort(port).catch(()=>{throw new Error('Configured llama-server loopback port is not available.');});
    const base='http://127.0.0.1:'+selectedPort;
    const key=randomBytes(32).toString('hex');
    const dir=await mkdtemp(join(tmpdir(),'soulbot-llama-'));
    const keyPath=join(dir,'local.key');
    let child:ChildProcess|undefined;
    const owner=this.#server;
    try {
      await writeFile(keyPath,key+'\n',{mode:0o600,signal:lifetime});
      lifetime.throwIfAborted();
      let exited=false; let launched=true;
      child=this.#spawn(executable,['--model',model,'--alias',modelId,'--ctx-size',String(contextSize),
        '--host','127.0.0.1','--port',String(selectedPort),'--api-key-file',keyPath,'--no-webui'],{shell:false,windowsHide:true,stdio:'ignore',env:runtimeEnv(),signal:lifetime});
      child.on('error',()=>{launched=false;});
      child.on('close',()=>{
        exited=true;
        if(this.#server===owner)this.#server=undefined;
        void rm(dir,{recursive:true,force:true}).catch(()=>{});
      });
      const deadline=AbortSignal.timeout(90_000);
      const startup=AbortSignal.any([lifetime,deadline]);
      while(!startup.aborted&&launched&&!exited){
        try {
          const ready=await fetch(base+'/v1/models',{headers:{Authorization:'Bearer '+key},redirect:'error',
            signal:AbortSignal.any([startup,AbortSignal.timeout(600)])});
          if(!ready.ok){await ready.body?.cancel().catch(()=>{});}
          else {
            const index=await jsonLimited(ready) as {data?:{id?:string}[]};
            if(!exited&&launched&&Array.isArray(index.data)&&index.data.some(m=>m.id===modelId)) return {base,key};
          }
        }catch{/* model may still be loading */}
        await delay(125,undefined,{signal:startup}).catch(()=>{});
      }
      lifetime.throwIfAborted();
      throw new Error(exited||!launched ? 'llama-server failed to start. Check runtime, model and loopback port.' :
        'llama-server did not become ready in 90 seconds.');
    } catch (e) {
      if(child){child.kill();}
      else {await rm(dir,{recursive:true,force:true}).catch(()=>{});}
      throw e;
    }
  }

  async #run(label:string, bin:string, args:string[], signal:AbortSignal, stdin?:string):Promise<void> {
    signal.throwIfAborted();
    return new Promise((ok,fail)=>{
      const child=this.#spawn(bin,args,{shell:false,windowsHide:true,stdio:[stdin===undefined?'ignore':'pipe','ignore','ignore'],env:runtimeEnv(),signal});
      child.once('error',err=>{
        if(!signal.aborted) fail(new Error('Unable to launch '+label+' ('+(err as NodeJS.ErrnoException).code+').'));
      });
      child.once('close',code=>{
        if(signal.aborted){fail(signal.reason);return;}
        if(code===0) ok(); else fail(new Error(label+' exited with code '+(code??'unknown')+'.'));
      });
      if(stdin!==undefined&&child.stdin){
        child.stdin.on('error',()=>{});
        child.stdin.end(stdin,'utf8');
      }
    });
  }
}

