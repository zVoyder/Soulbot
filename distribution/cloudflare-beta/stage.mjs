// Manually authorized unauthenticated-download beta; never generates updater metadata.
import {createReadStream} from 'node:fs';
import {mkdir,stat,writeFile} from 'node:fs/promises';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
const [installer,version,pin,out]=process.argv.slice(2);
if(!installer||!/^\d+\.\d+\.\d+$/.test(version)||!/^\w{64}$/.test(pin)||!out)throw Error('Usage: node stage.mjs EXE VERSION SHA256 NEW_DIRECTORY');
const name=`Soulbot-${version}-beta-win-x64-setup.exe`, {size}=await stat(installer), limit=20*1024*1024;
if(size<1||size>40*limit)throw Error('Unexpected size');
await mkdir(out);const dir=join(out,'_parts',name);await mkdir(dir,{recursive:true});const hash=createHash('sha256');let n=0,bytes=0;
for await(const chunk of createReadStream(installer,{highWaterMark:limit})){
 if(chunk.length!==Math.min(limit,size-bytes))throw Error('Unexpected read boundary');hash.update(chunk);await writeFile(join(dir,`part-${n++}.bin`),chunk,{flag:'wx'});bytes+=chunk.length;
}
const digest=hash.digest('hex');if(bytes!==size||digest!==pin.toLowerCase())throw Error('Artifact SHA mismatch');
await writeFile(join(dir,'parts.json'),JSON.stringify({size,parts:n}),{flag:'wx'});
await writeFile(join(out,'sha256.txt'),`${digest}  ${name}\n`,{flag:'wx'});
console.log(JSON.stringify({version,name,parts:n,size,sha256:digest,authenticode:'unsigned',automaticUpdates:false}));
