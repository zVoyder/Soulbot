'use strict';
const {test}=require('node:test');const assert=require('node:assert/strict');const vm=require('node:vm');const fs=require('node:fs');const path=require('node:path');
const code=fs.readFileSync(path.join(__dirname,'..','web','voice-aura.js'),'utf8');
function fixture(){
  const listeners=new Map(),events=new Map(),frames=new Map();let serial=0,draws=0,observe,resize;
  const element=()=>({dataset:{},hidden:false,getClientRects:()=>[{}],getBoundingClientRect:()=>({width:200,height:200}),addEventListener:(name,fn)=>events.set(name,fn)});
  const orb=element(),canvas=element(),stage=element(),pane=element();canvas.getContext=()=>gl;
  const gl={VERTEX_SHADER:1,FRAGMENT_SHADER:2,COMPILE_STATUS:3,LINK_STATUS:4,ARRAY_BUFFER:5,STATIC_DRAW:6,FLOAT:7,DEPTH_TEST:8,BLEND:9,TRIANGLE_STRIP:10,
    createShader:()=>({}),shaderSource(){},compileShader(){},getShaderParameter:()=>true,deleteShader(){},createProgram:()=>({}),attachShader(){},linkProgram(){},getProgramParameter:()=>true,useProgram(){},createBuffer:()=>({}),bindBuffer(){},bufferData(){},getAttribLocation:()=>0,enableVertexAttribArray(){},vertexAttribPointer(){},getUniformLocation:()=>({}),disable(){},viewport(){},uniform2f(){},uniform1f(){},uniform3f(){},drawArrays(){draws++;},deleteBuffer(){},deleteProgram(){}};
  const elements={'voice-orb':orb,'voice-aura-canvas':canvas,'talk-stage':stage,'screen-talk':pane};
  const document={hidden:false,hasFocus:()=>true,getElementById:name=>elements[name],addEventListener:(name,fn)=>listeners.set('doc:'+name,fn)};
  const window={devicePixelRatio:2,matchMedia:()=>({matches:false,addEventListener(){}}),addEventListener:(name,fn)=>listeners.set(name,fn)};
  class MutationObserver{constructor(fn){observe=fn;}observe(){}}class ResizeObserver{constructor(fn){resize=fn;}observe(){}}
  const ctx=vm.createContext({window,document,MutationObserver,ResizeObserver,requestAnimationFrame:fn=>{frames.set(++serial,fn);return serial;},cancelAnimationFrame:id=>frames.delete(id)});
  vm.runInContext(code,ctx);
  const tick=t=>{const queued=[...frames.values()];frames.clear();for(const f of queued)f(t);};
  return {orb,canvas,stage,pane,document,frames,listeners,events,tick,observe:()=>observe(),resize:()=>resize(),draws:()=>draws};
}
test('shader renders at bounded square resolution and pauses in other tabs and unfocused windows',()=>{
  const f=fixture();assert.equal(f.frames.size,1);f.tick(10);assert.equal(f.draws(),1);assert.equal(f.canvas.width,256);assert.equal(f.canvas.height,256);assert.equal(f.orb.dataset.shaderReady,'true');
  f.listeners.get('blur')();assert.equal(f.frames.size,0);assert.equal(f.orb.dataset.auraPaused,'true');f.tick(200);assert.equal(f.draws(),1);
  f.listeners.get('focus')();f.tick(300);assert.equal(f.draws(),2);
  f.pane.hidden=true;f.observe();assert.equal(f.frames.size,0);f.tick(400);assert.equal(f.draws(),2);
  f.pane.hidden=false;f.observe();f.tick(500);assert.equal(f.draws(),3);
  f.document.hidden=true;f.listeners.get('doc:visibilitychange')();assert.equal(f.frames.size,0);
  f.document.hidden=false;f.listeners.get('doc:visibilitychange')();f.tick(600);assert.equal(f.draws(),4);
});
test('context loss stops GPU animation and returns to procedural fallback',()=>{
  const f=fixture();f.tick(10);let prevented=false;f.events.get('webglcontextlost')({preventDefault:()=>{prevented=true;}});assert.ok(prevented);assert.equal(f.frames.size,0);assert.equal(f.orb.dataset.shaderReady,undefined);
});
