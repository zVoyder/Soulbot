// Inputs are already-built, already-signed qualified release artifacts.
// This script never signs or reads private key material.
import {createReadStream} from 'node:fs';
import {mkdir,readFile,stat,writeFile} from 'node:fs/promises';
import {basename,join} from 'node:path';
import {createHash} from 'node:crypto';
const [installer, manifest, publicOrigin, output]=process.argv.slice(2);
if(!installer||!manifest||!output||!publicOrigin)throw Error('Usage: node stage.mjs SIGNED_EXE TAURI_LATEST_JSON HTTPS_WORKER_ORIGIN FRESH_DIRECTORY');
const origin=new URL(publicOrigin);
if(origin.protocol!=='https:'||origin.origin!==publicOrigin)throw Error('Expected exact approved HTTPS origin');
const doc=await readFile(manifest,'utf8'), feed=JSON.parse(doc);
const name=basename(installer), {version}=feed;
if(!/^\d+\.\d+\.\d+$/.test(version)||name!=='Soulbot-'+version+'-win-x64-setup.exe')throw Error('Versioned installer filename must match Tauri manifest version');
const target=feed.platforms?.['windows-x86_64'];
if(target?.url!==origin.origin+'/releases/'+name||!target.signature)throw Error('Manifest must reference the exact installer URL and include its Tauri signature');
const {size}=await stat(installer), limit=20*1024*1024;
if(size<1||size>40*limit)throw Error('Unexpected artifact size');
await mkdir(output);
const dir=join(output,'_parts',name);await mkdir(dir,{recursive:true});
const hash=createHash('sha256');let n=0,bytes=0;
for await (const chunk of createReadStream(installer,{highWaterMark:limit})){
 if(chunk.length!==Math.min(limit,size-bytes))throw Error('Installer size changed or unexpected read boundary');
 hash.update(chunk);await writeFile(join(dir,'part-'+n+'.bin'),chunk,{flag:'wx'});n++;bytes+=chunk.length;
}
if(bytes!==size)throw Error('Installer length changed during staging');
await writeFile(join(dir,'parts.json'),JSON.stringify({size,parts:n}),{flag:'wx'});
await writeFile(join(output,'_parts','latest.json'),doc,{flag:'wx'});
console.log(JSON.stringify({version,parts:n,size,sha256:hash.digest('hex')}));
