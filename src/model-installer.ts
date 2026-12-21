import {createHash} from 'node:crypto';
import {createWriteStream} from 'node:fs';
import {mkdir, mkdtemp, readFile, rename, rm, lstat, writeFile} from 'node:fs/promises';
import {dirname, join} from 'node:path';
import {Readable, Transform} from 'node:stream';
import {pipeline} from 'node:stream/promises';

export type PackageFile = {path:string; bytes:number; sha256:string};
export type CatalogPackage = {id:string; kind:'llm'|'stt'|'tts'; source:string; revision:string; files:PackageFile[]};
export type InstallProgress = {path:string; receivedBytes:number; totalBytes:number};
type InstallOptions = {signal?:AbortSignal; onProgress?:(progress:InstallProgress)=>void; fetcher?:typeof fetch};

function validate(pkg:CatalogPackage) {
  const part=/^[A-Za-z0-9][A-Za-z0-9_.-]*$/;
  const validPart=(s:string)=>part.test(s)&&!s.endsWith('.')&&!/^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)/i.test(s);
  const source=pkg.source.split('/');
  if(!/^[a-z0-9][a-z0-9-]*$/.test(pkg.id)||source.length!==2||!source.every(validPart)||!(/^[a-f0-9]{40}$/.test(pkg.revision))
     || !['llm','stt','tts'].includes(pkg.kind)||pkg.files.length<1||pkg.files.length>20) throw new Error('Invalid model package');
  const seen=new Set<string>();
  for(const file of pkg.files){
    const lower=file.path.toLowerCase();
    const leaf=lower.split('/').at(-1)!;
    if(!file.path.split('/').every(validPart)||seen.has(lower)||leaf==='soulbot-package.json'
       ||!/^[a-f0-9]{64}$/.test(file.sha256)||!Number.isSafeInteger(file.bytes)||file.bytes<1||
       !(/\.(?:gguf|bin|onnx|json|txt|md)$/i.test(leaf)||leaf==='model_card')) throw new Error('Invalid model asset');
    seen.add(lower);
  }
  const total=pkg.files.reduce((sum,f)=>sum+f.bytes,0);
  if(!Number.isSafeInteger(total)) throw new Error('Invalid package size');
  return total;
}

export async function installCatalogPackage(root:string, pkg:CatalogPackage, options:InstallOptions={}) {
  const totalBytes=validate(pkg);
  const signal=options.signal ?? new AbortController().signal;
  signal.throwIfAborted();
  const fetcher=options.fetcher ?? fetch;
  await mkdir(root,{recursive:true});
  const destination=join(root,`${pkg.id}-${pkg.revision}`);
  const metadata={id:pkg.id,revision:pkg.revision,kind:pkg.kind,files:pkg.files};
  const recorded=join(destination,'soulbot-package.json');
  try {
    const existing=JSON.parse(await readFile(recorded,'utf8'));
    if(JSON.stringify(existing)!==JSON.stringify(metadata)) throw new Error('Existing package metadata differs');
    for(const entry of pkg.files){
      const asset=await lstat(join(destination,...entry.path.split('/'))).catch(()=>null);
      if(!asset?.isFile()||asset.size!==entry.bytes) throw new Error('Existing package is incomplete');
    }
    return {directory:destination, alreadyInstalled:true};
  } catch(error) {
    if((error as NodeJS.ErrnoException).code!=='ENOENT') throw error;
  }
  const staging=await mkdtemp(join(root,'.soulbot-download-'));
  let receivedBytes=0;
  try {
    for(const entry of pkg.files){
      signal.throwIfAborted();
      const parts=entry.path.split('/');
      const remote=new URL(`https://huggingface.co/${pkg.source}/resolve/${pkg.revision}/${parts.map(encodeURIComponent).join('/')}`);
      const response=await fetcher(remote,{signal});
      if(!response.ok||!response.body||(response.url && new URL(response.url).protocol!=='https:'))
        throw new Error('Model download failed');
      const output=join(staging,...parts);
      await mkdir(dirname(output),{recursive:true});
      const hash=createHash('sha256'); let size=0;
      const verifier=new Transform({transform(chunk:Buffer,_encoding,callback){
        size+=chunk.length;
        if(size>entry.bytes){callback(new Error('Model exceeds declared size'));return;}
        receivedBytes+=chunk.length;
        hash.update(chunk);
        try { options.onProgress?.({path:entry.path,receivedBytes,totalBytes}); }
        catch(error) {callback(error as Error);return;}
        callback(null,chunk);
      }});
      await pipeline(Readable.fromWeb(response.body as import('node:stream/web').ReadableStream),verifier,createWriteStream(output,{flags:'wx'}),{signal});
      if(size!==entry.bytes||hash.digest('hex')!==entry.sha256) throw new Error('Model integrity check failed');
    }
    await writeFile(join(staging,'soulbot-package.json'),JSON.stringify(metadata),{flag:'wx'});
    signal.throwIfAborted();
    await rename(staging,destination);
    return {directory:destination, alreadyInstalled:false};
  } finally { await rm(staging,{recursive:true,force:true}); }
}
