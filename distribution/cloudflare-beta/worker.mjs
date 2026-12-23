// Manual unsigned beta delivery only. No updater endpoint or signature is fabricated.
const CHUNK=20*1024*1024, MAX_PARTS=40;
const artifact=/^\/releases\/(Soulbot-[0-9]+\.[0-9]+\.[0-9]+-beta-win-x64-setup\.exe)$/;
const miss=(status=404)=>new Response(null,{status});
function interval(range,size){
 if(!range)return [0,size-1,false];
 const m=/^bytes=(\d{0,12})-(\d{0,12})$/.exec(range);
 if(!m||(!m[1]&&!m[2]))return null;
 const a=m[1]?Number(m[1]):Math.max(0,size-Number(m[2]));
 const b=m[1]&&m[2]?Math.min(size-1,Number(m[2])):size-1;
 return a<size&&a<=b?[a,b,true]:null;
}
export default {async fetch(req,{ASSETS},ctx){
 const url=new URL(req.url);
 if(!['GET','HEAD'].includes(req.method))return new Response(null,{status:405,headers:{Allow:'GET, HEAD'}});
 const get=(path)=>ASSETS.fetch(new Request(new URL(path,url.origin)));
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
 // Workers strips manual Content-Length from ordinary ReadableStreams. Use
 // FixedLengthStream in production and keep the async asset calls in the
 // request context via waitUntil. The Node fallback exists only for tests.
 const stream=typeof FixedLengthStream==='function'?new FixedLengthStream(end-start+1):new TransformStream();
 const writer=stream.writable.getWriter();
 const pump=async()=>{
  let cursor=start,reader;
  try{
   while(cursor<=end){
    const index=Math.floor(cursor/CHUNK), expected=Math.min(CHUNK,size-index*CHUNK);
    const reply=await get(dir+'/part-'+index+'.bin');
    if(reply.status!==200||!reply.body)throw Error('Release part unavailable');
    const contentLength=reply.headers.get('Content-Length');
    if(contentLength!==null&&Number(contentLength)!==expected)throw Error('Release part size mismatch');
    reader=reply.body.getReader();let seen=0,skip=cursor-index*CHUNK;
    for(;;){
     const {value,done}=await reader.read();
     if(done){if(seen!==expected)throw Error('Truncated release part');reader=null;break;}
     if(seen+value.byteLength>expected)throw Error('Oversize release part');
     seen+=value.byteLength;
     const from=Math.min(skip,value.byteLength);skip-=from;
     const payload=value.subarray(from,from+Math.min(end-cursor+1,value.byteLength-from));
     if(payload.byteLength){await writer.write(payload);cursor+=payload.byteLength;}
     if(cursor>end){await reader.cancel();reader=null;break;}
    }
   }
   await writer.close();
  }catch(error){if(reader)await reader.cancel().catch(()=>{});await writer.abort(error).catch(()=>{});}
 };
 const task=pump();if(ctx)ctx.waitUntil(task);
 return new Response(stream.readable,{status,headers});
}};
