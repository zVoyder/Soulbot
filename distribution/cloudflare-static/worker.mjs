const CHUNK=20*1024*1024, MAX_PARTS=40;
const artifact=/^\/releases\/(Soulbot-[0-9]+\.[0-9]+\.[0-9]+-win-x64-setup\.exe)$/;
const miss=(status=404)=>new Response(null,{status});
function interval(range,size){
 if(!range)return [0,size-1,false];
 const m=/^bytes=(\d{0,12})-(\d{0,12})$/.exec(range);
 if(!m||(!m[1]&&!m[2]))return null;
 const a=m[1]?Number(m[1]):Math.max(0,size-Number(m[2]));
 const b=m[1]&&m[2]?Math.min(size-1,Number(m[2])):size-1;
 return a<size&&a<=b?[a,b,true]:null;
}
export default {async fetch(req,{ASSETS}){
 const url=new URL(req.url);
 if(!['GET','HEAD'].includes(req.method))return new Response(null,{status:405,headers:{Allow:'GET, HEAD'}});
 const get=(path)=>ASSETS.fetch(new Request(new URL(path,url.origin)));
 if(url.pathname==='/updates/latest.json'){
  const manifest=await get('/_parts/latest.json');
  if(manifest.status!==200)return miss();
  return new Response(req.method==='HEAD'?null:manifest.body,{headers:{'Cache-Control':'no-store','Content-Type':'application/json','X-Content-Type-Options':'nosniff'}});
 }
 const match=artifact.exec(url.pathname);
 if(!match)return miss();
 const [,name]=match,dir='/_parts/'+name;
 let meta;
 try{
  const result=await get(dir+'/parts.json');if(result.status!==200)return miss();
  meta=await result.json();
 }catch{return miss(502);}
 const {size,parts}=meta??{};
 if(!Number.isSafeInteger(size)||size<1||size>CHUNK*MAX_PARTS||!Number.isInteger(parts)||parts!==Math.ceil(size/CHUNK))return miss(502);
 const bound=interval(req.headers.get('range'),size);
 if(!bound)return new Response(null,{status:416,headers:{'Content-Range':'bytes */'+size}});
 const [start,end,partial]=bound;
 const headers={'Content-Type':'application/octet-stream','Content-Disposition':'attachment; filename="'+name+'"','Content-Length':String(end-start+1),'Accept-Ranges':'bytes','Cache-Control':'public, max-age=31536000, immutable, no-transform','X-Content-Type-Options':'nosniff'};
 if(partial)headers['Content-Range']='bytes '+start+'-'+end+'/'+size;
 const status=partial?206:200;
 if(req.method==='HEAD')return new Response(null,{status,headers});
 let cursor=start,reader=null,remaining=0,skip=0;
 const stream=new ReadableStream({
  async pull(controller){
   try{
    while(cursor<=end){
     if(!reader){
      const index=Math.floor(cursor/CHUNK);
      const reply=await get(dir+'/part-'+index+'.bin');
      const expected=Math.min(CHUNK,size-index*CHUNK);
      if(reply.status!==200||!reply.body||Number(reply.headers.get('Content-Length'))!==expected)throw Error('Release part unavailable');
      reader=reply.body.getReader();remaining=expected;skip=cursor-index*CHUNK;
     }
     const {value,done}=await reader.read();
     if(done){if(remaining!==0)throw Error('Truncated release part');reader=null;continue;}
     if(value.length>remaining)throw Error('Oversize release part');
     remaining-=value.length;
     const from=Math.min(skip,value.length);skip-=from;
     const payload=value.subarray(from,from+Math.min(end-cursor+1,value.length-from));
     if(!payload.length)continue;
     controller.enqueue(payload);cursor+=payload.length;
     if(cursor>end){
      await reader.cancel();reader=null;controller.close();
     }
     return;
    }
    controller.close();
   }catch(error){if(reader)await reader.cancel().catch(()=>{});controller.error(error);}
  },
  async cancel(){if(reader)await reader.cancel();}
 });
 return new Response(stream,{status,headers});
}};
