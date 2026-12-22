import test from "node:test";
import assert from "node:assert/strict";
import worker from "./worker.mjs";

const data = new TextEncoder().encode("0123456789");
const known = new Set(["updates/latest.json", "releases/Soulbot_0.1.1_x64-setup.exe"]);
const storage = {
  async head(k) { return known.has(k) ? {size:data.length,httpEtag:'"fixture"'} : null; },
  async get(k, opts) {
    if (!known.has(k)) return null;
    const r=opts?.range;
    return {body:r?data.slice(r.offset,r.offset+r.length):data,httpEtag:'"fixture"'};
  }
};
const request=(path,init)=>worker.fetch(new Request("https://downloads.example.test"+path,init),{RELEASES:storage});
test("latest revalidates; immutable versioned artifacts cache and stream",async()=>{
  let r=await request("/updates/latest.json");
  assert.equal(r.status,200);assert.equal(r.headers.get("Cache-Control"),"no-store");
  assert.equal(await r.text(),"0123456789");
  r=await request("/releases/Soulbot_0.1.1_x64-setup.exe");
  assert.equal(r.status,200);assert.match(r.headers.get("Cache-Control"),/immutable/);
  assert.match(r.headers.get("Content-Disposition"),/Soulbot_0.1.1/);
  assert.equal(await r.text(),"0123456789");
});
test("HEAD, byte range and bounded suffix",async()=>{
  const path="/releases/Soulbot_0.1.1_x64-setup.exe";
  let r=await request(path,{method:"HEAD"});
  assert.equal(r.status,200);assert.equal(r.headers.get("Content-Length"),"10");
  assert.equal(await r.text(),"");
  for (const [range,want,expected] of [["bytes=2-5","2345","bytes 2-5/10"],["bytes=-3","789","bytes 7-9/10"],["bytes=8-","89","bytes 8-9/10"]]){
    r=await request(path,{headers:{Range:range}});
    assert.equal(r.status,206);assert.equal(r.headers.get("Content-Range"),expected);assert.equal(await r.text(),want);
  }
  assert.equal((await request(path,{headers:{Range:"bytes=11-"}})).status,416);
});
test("reject arbitrary keys, traversal, query strings, and mutations",async()=>{
  for (const path of ["/","/private/key","/releases/a%2fb.exe","/updates/other.json","/releases/nested/a.exe","/updates/latest.json?q=1","/releases/missing.exe"]){
    assert.equal((await request(path)).status,404,path);
  }
  assert.equal((await request("/updates/latest.json",{method:"POST"})).status,405);
});
