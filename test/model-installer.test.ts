import assert from 'node:assert/strict';
import test from 'node:test';
import {mkdtemp, readFile, readdir, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
import {installCatalogPackage,type CatalogPackage} from '../src/model-installer.ts';
const contents='small fixture';
const fixture:CatalogPackage={id:'voice-test',kind:'tts',source:'example/models',revision:'a'.repeat(40),
  files:[{path:'voice.onnx',bytes:contents.length,sha256:createHash('sha256').update(contents).digest('hex')}]};
const setup=()=>mkdtemp(join(tmpdir(),'soulbot-test-'));
test('one click streams, verifies and installs a pinned model without extra steps',async()=>{
  const root=await setup();
  try{
    let url='';let progress=0;
    const fetcher:typeof fetch=async input=>{url=input.toString();return new Response(contents);};
    const result=await installCatalogPackage(root,fixture,{fetcher,onProgress:p=>{progress=p.receivedBytes}});
    assert.equal(new URL(url).pathname,`/example/models/resolve/${fixture.revision}/voice.onnx`);
    assert.equal(progress,contents.length);
    assert.equal(await readFile(join(result.directory,'voice.onnx'),'utf8'),contents);
    assert.equal((await installCatalogPackage(root,fixture,{fetcher:async()=>{throw new Error('unexpected network')}})).alreadyInstalled,true);
    assert.equal((await readdir(root)).length,1);
  }finally{await rm(root,{recursive:true,force:true});}
});
test('bad contents and oversized assets leave no installed or partial package',async()=>{
  const root=await setup();
  try{
    await assert.rejects(installCatalogPackage(root,fixture,{fetcher:async()=>new Response('x'.repeat(contents.length))}),/integrity/);
    await assert.rejects(installCatalogPackage(root,fixture,{fetcher:async()=>new Response(contents+'!')}),/declared size/);
    assert.deepEqual(await readdir(root),[]);
  }finally{await rm(root,{recursive:true,force:true});}
});
test('stop and invalid paths do not leave partial files or download executable scripts',async()=>{
  const root=await setup();
  try{
    const controller=new AbortController();
    await assert.rejects(installCatalogPackage(root,fixture,{signal:controller.signal,fetcher:async()=>new Response(contents),onProgress:()=>controller.abort()}),{name:'AbortError'});
    const bad={...fixture,files:[{...fixture.files[0],path:'../arbitrary.exe'}]};
    await assert.rejects(installCatalogPackage(root,bad,{fetcher:async()=>{throw new Error('unexpected network')}}),/Invalid model asset/);
    assert.deepEqual(await readdir(root),[]);
  }finally{await rm(root,{recursive:true,force:true});}
});
