'use strict';
const {test}=require('node:test');
const assert=require('node:assert/strict');
const vm=require('node:vm');
const fs=require('node:fs');
const path=require('node:path');
const code=fs.readFileSync(path.join(__dirname,'..','web','voice-aura.js'),'utf8');

function fixture(){
  const listeners=new Map(),events=new Map(),frames=new Map(),observers=new Map(),resizers=new Map();
  let serial=0,draws=0,clears=0,reads=0,contexts=0,options;
  const control={available:true,alpha:true,premultiplied:true,compile:true,link:true,lost:false,error:0,pixels:'valid'};
  const element=()=>({
    dataset:{},style:{},hidden:false,rect:{width:200,height:200},getClientRects:()=>[{}],
    getBoundingClientRect(){return this.rect;},addEventListener:(name,fn)=>events.set(name,fn)
  });
  const orb=element(),canvas=element(),stage=element(),pane=element();
  canvas.getContext=(_type,supplied)=>{contexts++;options=supplied;return control.available?gl:null;};
  const gl={
    VERTEX_SHADER:1,FRAGMENT_SHADER:2,COMPILE_STATUS:3,LINK_STATUS:4,ARRAY_BUFFER:5,STATIC_DRAW:6,FLOAT:7,
    DEPTH_TEST:8,BLEND:9,TRIANGLE_STRIP:10,RGBA:11,UNSIGNED_BYTE:12,COLOR_BUFFER_BIT:13,NO_ERROR:0,
    getContextAttributes:()=>({alpha:control.alpha,premultipliedAlpha:control.premultiplied}),
    isContextLost:()=>control.lost,getError:()=>control.error,
    get drawingBufferWidth(){return canvas.width;},get drawingBufferHeight(){return canvas.height;},
    createShader:()=>({}),shaderSource(){},compileShader(){},getShaderParameter:()=>control.compile,deleteShader(){},
    createProgram:()=>({}),attachShader(){},linkProgram(){},getProgramParameter:()=>control.link,useProgram(){},
    createBuffer:()=>({}),bindBuffer(){},bufferData(){},getAttribLocation:()=>0,enableVertexAttribArray(){},vertexAttribPointer(){},
    getUniformLocation:()=>({}),disable(){},viewport(){},uniform2f(){},uniform1f(){},uniform3f(){},
    clearColor(r,g,b,a){assert.deepEqual([r,g,b,a],[0,0,0,0]);},clear(){clears++;},drawArrays(){draws++;},
    readPixels(x,y,_w,_h,_fmt,_type,out){
      reads++;
      if(control.pixels==='opaque'){out.set([255,255,255,255]);return;}
      if(control.pixels==='blank'){out.fill(0);return;}
      if(control.pixels==='badPremultiply'){out.set([255,1,1,0]);return;}
      const mid=Math.floor(canvas.width/2);
      if(x===mid&&y===mid)out.set([60,100,80,200]);
      else if(y===mid){
        const radius=x/canvas.width*2-1;
        if(control.pixels==='hardDisc'){
          if(radius<.65)out.set([60,100,80,200]);else out.fill(0);
        }else if(control.pixels==='brightRim'){
          if(radius<.60)out.set([60,100,80,200]);
          else if(radius<.8)out.set([200,200,200,255]);else out.fill(0);
        }else if(radius>.40&&radius<.60)out.set([60,100,80,200]);
        else if(radius>.60&&radius<.80)out.set([30,48,38,92]);
        else if(radius>.80&&radius<.95)out.set([6,10,8,18]);
        else out.fill(0);
      }else out.fill(0);
    },
    deleteBuffer(){},deleteProgram(){}
  };
  const elements={'voice-orb':orb,'voice-aura-canvas':canvas,'talk-stage':stage,'screen-talk':pane};
  const document={hidden:false,hasFocus:()=>true,getElementById:name=>elements[name],addEventListener:(name,fn)=>listeners.set('doc:'+name,fn)};
  const reduce={matches:false,addEventListener:(name,fn)=>listeners.set('reduce:'+name,fn)};
  const window={devicePixelRatio:2,matchMedia:()=>reduce,addEventListener:(name,fn)=>listeners.set(name,fn)};
  class MutationObserver{constructor(fn){this.fn=fn;}observe(target){observers.set(target,this.fn);}}
  class ResizeObserver{constructor(fn){this.fn=fn;}observe(target){resizers.set(target,this.fn);}}
  const ctx=vm.createContext({window,document,MutationObserver,ResizeObserver,requestAnimationFrame:fn=>{frames.set(++serial,fn);return serial;},cancelAnimationFrame:id=>frames.delete(id)});
  vm.runInContext(code,ctx);
  const tick=t=>{const queued=[...frames.values()];frames.clear();for(const f of queued)f(t);};
  return {orb,canvas,stage,pane,document,frames,listeners,events,control,reduce,tick,
    observe:()=>observers.get(pane)(),observeStage:()=>observers.get(stage)(),resize:()=>resizers.get(orb)(),
    draws:()=>draws,clears:()=>clears,reads:()=>reads,contexts:()=>contexts,options:()=>options};
}

test('sphere remains hidden until a verified transparent actual frame, and pauses in other tabs and unfocused windows',()=>{
  const f=fixture();
  assert.equal(f.canvas.style.visibility,'hidden');assert.equal(f.orb.dataset.shaderReady,undefined);assert.equal(f.frames.size,1);
  f.tick(10);assert.equal(f.draws(),1);assert.equal(f.clears(),1);assert.equal(f.reads(),8);
  assert.equal(f.canvas.width,256);assert.equal(f.canvas.height,256);
  assert.equal(f.orb.dataset.shaderReady,'true');assert.equal(f.canvas.style.visibility,'visible');
  assert.equal(f.options().alpha,true);assert.equal(f.options().premultipliedAlpha,true);assert.equal(f.options().preserveDrawingBuffer,true);
  assert.equal(f.canvas.style.backgroundColor,'transparent');
  assert.equal(f.canvas.style.clipPath,'circle(49.5% at 50% 50%)');
  f.listeners.get('blur')();assert.equal(f.frames.size,0);assert.equal(f.orb.dataset.auraPaused,'true');
  assert.equal(f.canvas.style.visibility,'hidden');assert.equal(f.orb.dataset.shaderReady,undefined);
  f.tick(200);assert.equal(f.draws(),1);
  f.listeners.get('focus')();f.tick(300);assert.equal(f.draws(),2);assert.equal(f.reads(),16);
  f.pane.hidden=true;f.observe();assert.equal(f.frames.size,0);f.tick(400);assert.equal(f.draws(),2);
  f.pane.hidden=false;f.observe();f.tick(500);assert.equal(f.draws(),3);
  f.document.hidden=true;f.listeners.get('doc:visibilitychange')();assert.equal(f.frames.size,0);
  f.document.hidden=false;f.listeners.get('doc:visibilitychange')();f.tick(600);assert.equal(f.draws(),4);
});
test('context loss immediately hides canvas, avoids retries until restoration, and revalidates',()=>{
  const f=fixture();f.tick(10);let prevented=false;
  f.control.lost=true;
  f.events.get('webglcontextlost')({preventDefault:()=>{prevented=true;}});
  assert.ok(prevented);assert.equal(f.frames.size,0);assert.equal(f.orb.dataset.shaderReady,undefined);assert.equal(f.canvas.style.visibility,'hidden');
  f.resize();f.listeners.get('focus')();f.tick(20);assert.equal(f.contexts(),1);assert.equal(f.frames.size,0);
  f.control.lost=false;f.events.get('webglcontextrestored')();f.tick(30);
  assert.equal(f.contexts(),2);assert.equal(f.draws(),2);assert.equal(f.orb.dataset.shaderReady,'true');
});
test('opaque white, invalid, blank, or non-alpha WebGL frames never hide the CSS fallback',()=>{
  for(const kind of ['opaque','blank','badPremultiply','hardDisc','brightRim','noAlpha','noPremultiply','compile','link','error','unsupported']){
    const f=fixture();
    if(kind==='noAlpha')f.control.alpha=false;
    else if(kind==='noPremultiply')f.control.premultiplied=false;
    else if(kind==='compile')f.control.compile=false;
    else if(kind==='link')f.control.link=false;
    else if(kind==='error')f.control.error=1282;
    else if(kind==='unsupported')f.control.available=false;
    else f.control.pixels=kind;
    f.tick(1);
    assert.equal(f.canvas.style.visibility,'hidden',kind);
    assert.equal(f.orb.dataset.shaderReady,undefined,kind);
    assert.equal(f.frames.size,0,kind);
    assert.equal(f.orb.dataset.auraPaused,'false',kind); // animated CSS fallback allowed while visible
    f.resize();assert.equal(f.frames.size,0,kind); // unsupported driver cannot retry endlessly
    Object.assign(f.control,{alpha:true,premultiplied:true,compile:true,link:true,error:0,available:true,pixels:'valid'});
    f.listeners.get('blur')();f.listeners.get('focus')();f.tick(100);
    assert.equal(f.orb.dataset.shaderReady,'true',kind);
  }
});
test('tiny viewport keeps internal canvas square and hidden through resize/zero extent',()=>{
  const f=fixture();f.tick(10);
  f.canvas.rect={width:77,height:73};f.resize();
  assert.equal(f.canvas.style.visibility,'hidden');
  f.tick(20);assert.equal(f.canvas.width,95);assert.equal(f.canvas.height,95);assert.equal(f.orb.dataset.shaderReady,'true');
  f.canvas.rect={width:0,height:0};f.resize();f.tick(30);
  assert.equal(f.orb.dataset.shaderReady,undefined);assert.equal(f.frames.size,0);
  f.canvas.rect={width:100,height:100};f.resize();f.tick(40);
  assert.equal(f.canvas.width,130);assert.equal(f.canvas.height,130);assert.equal(f.orb.dataset.shaderReady,'true');
});
test('frame rate is bounded; reduced motion renders one static frame and reacts to a stage change',()=>{
  const f=fixture();f.tick(1);f.tick(17);f.tick(34);assert.equal(f.draws(),1);
  f.tick(90);assert.equal(f.draws(),2);assert.equal(f.reads(),8);
  f.stage.dataset.stage='speaking';f.tick(100);assert.equal(f.draws(),2);
  f.tick(125);assert.equal(f.draws(),3);
  f.reduce.matches=true;f.listeners.get('reduce:change')();f.tick(140);
  assert.equal(f.frames.size,0);assert.equal(f.draws(),4);
  f.stage.dataset.stage='thinking';f.observeStage();f.tick(141);
  assert.equal(f.frames.size,0);assert.equal(f.draws(),5);
});
