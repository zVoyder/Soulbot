import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp, writeFile, readFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import worker from './worker.mjs';
test('exact original bytes across 20 MiB boundary, standard Tauri manifest, Range/HEAD, private paths',async()=>{
 const root=await mkdtemp(join(tmpdir(),'soulbot-chunk-'));
 try{
 const name='Soulbot-0.1.5-win-x64-setup.exe', origin='https://release.example.test', path='/releases/'+name;
 const installer=join(root,name), output=join(root,'assets'), feed=join(root,'tauri.json');
 const bytes=Buffer.alloc(20*1024*1024+15,83);for(let i=bytes.length-25;i<bytes.length;i++)bytes[i]=i%255;
 await writeFile(installer,bytes);
 const metadata=JSON.stringify({version:'0.1.5',platforms:{'windows-x86_64':{url:origin+path,signature:'test-fixture-not-a-real-signature'}}});
 await writeFile(feed,metadata);
 const stage=spawnSync(process.execPath,[fileURLToPath(new URL('./stage.mjs',import.meta.url)),installer,feed,origin,output],{encoding:'utf8'});
 assert.equal(stage.status,0,stage.stderr);
 const env={ASSETS:{async fetch(req){
 const p=new URL(req.url).pathname;
 try{const b=await readFile(join(output,p));return new Response(b,{headers:{'Content-Length':String(b.length)}});}catch{return new Response(null,{status:404});}
 }}};
 const get=(p,options)=>worker.fetch(new Request(origin+p,options),env);
 const res=await get(path);assert.equal(res.status,200);assert.deepEqual(Buffer.from(await res.arrayBuffer()),bytes);
 const h=await get(path,{method:'HEAD'});assert.equal(h.headers.get('Content-Length'),String(bytes.length));assert.equal(h.body,null);
 const from=bytes.length-19,to=bytes.length-11;
 const part=await get(path,{headers:{range:'bytes='+from+'-'+to}});assert.equal(part.status,206);assert.deepEqual(Buffer.from(await part.arrayBuffer()),bytes.subarray(from,to+1));
 assert.equal((await get(path,{headers:{range:'bytes=0-4,9-20'}})).status,416);
 assert.equal((await get('/_parts/'+name+'/part-0.bin')).status,404);
 assert.equal((await get(path,{method:'POST'})).status,405);
 const m=await get('/updates/latest.json');assert.equal(await m.text(),metadata);assert.equal(m.headers.get('Cache-Control'),'no-store');
 await rm(join(output,'_parts',name,'part-1.bin'));
 const truncated=await get(path);
 await assert.rejects(truncated.arrayBuffer(),/part unavailable/);
 }finally{await rm(root,{force:true,recursive:true});}
});
