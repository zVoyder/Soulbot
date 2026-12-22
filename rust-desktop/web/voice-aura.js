'use strict';
(() => {
  const orb=document.getElementById('voice-orb');
  const canvas=document.getElementById('voice-aura-canvas');
  const stage=document.getElementById('talk-stage');
  const pane=document.getElementById('screen-talk');
  if(!orb||!canvas||!stage||!pane)return;
  const VERTEX=`attribute vec2 a_position;
  void main(){gl_Position=vec4(a_position,0.0,1.0);}`;
  const FRAGMENT=`precision mediump float;
  uniform vec2 u_resolution;
  uniform float u_time;
  uniform float u_level;
  uniform vec3 u_tint;
  uniform float u_energy;
  float hash(vec2 p){return fract(sin(dot(p,vec2(127.1,311.7)))*43758.5453);}
  float noise(vec2 p){vec2 i=floor(p),f=fract(p);vec2 u=f*f*(3.0-2.0*f);return mix(mix(hash(i),hash(i+vec2(1.,0.)),u.x),mix(hash(i+vec2(0.,1.)),hash(i+vec2(1.,1.)),u.x),u.y);}
  void main(){
    vec2 p=(gl_FragCoord.xy/u_resolution-.5)*2.0;
    float r=length(p),a=atan(p.y,p.x);
    float t=u_time*.47;
    vec2 swirl=vec2(cos(t),sin(t))*.55;
    float f=noise(p*3.0+swirl)+.44*noise(p*6.0-swirl*.8);
    float radial=.48+.055*sin(a*3.0+t)+.034*sin(a*5.0-t*.83)+.077*(f-.7)+u_level*.07;
    float width=.095+.033*(f-.4)+.025*u_level;
    float rim=exp(-pow((r-radial)/max(.045,width),2.));
    float lobes=.53+.47*sin(a*2.0+t*.71+f*2.4);
    float accent=exp(-pow((r-radial+.035)/.062,2.))*pow(max(lobes,0.),2.);
    float diffuse=exp(-r*r/ .24)*.22;
    float exterior=1.0-smoothstep(.72,.99,r);
    float alpha=clamp((rim*(.17+.28*lobes)+accent*.34+diffuse)*exterior*(.62+u_energy*.25+u_level*.48),0.0,.79);
    vec3 tint=mix(u_tint,vec3(.88,1.0,.95),accent*.35);
    gl_FragColor=vec4(tint,alpha);
  }`;
  const reduce=window.matchMedia?.('(prefers-reduced-motion: reduce)');
  let focused=typeof document.hasFocus==='function'?document.hasFocus():true;
  let gl,program,vertex,fragment,buffer,uniforms;
  let raf=null,last=0,clock=0,needsSize=true,ready=false;
  function disposeGl(){
    if(gl){try{if(buffer)gl.deleteBuffer(buffer);if(program)gl.deleteProgram(program);if(vertex)gl.deleteShader(vertex);if(fragment)gl.deleteShader(fragment);}catch{}}
    gl=program=vertex=fragment=buffer=uniforms=null;ready=false;delete orb.dataset.shaderReady;
  }
  function compile(kind,source){const shader=gl.createShader(kind);gl.shaderSource(shader,source);gl.compileShader(shader);if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS)){gl.deleteShader(shader);throw Error('Aura shader unavailable');}return shader;}
  function initialize(){
    if(gl&&program)return true;
    try{
      gl=canvas.getContext('webgl',{alpha:true,premultipliedAlpha:false,antialias:false,depth:false,stencil:false,powerPreference:'low-power',preserveDrawingBuffer:false});
      if(!gl)return false;
      vertex=compile(gl.VERTEX_SHADER,VERTEX);fragment=compile(gl.FRAGMENT_SHADER,FRAGMENT);
      program=gl.createProgram();gl.attachShader(program,vertex);gl.attachShader(program,fragment);gl.linkProgram(program);
      if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error('Aura shader unavailable');
      gl.useProgram(program);buffer=gl.createBuffer();gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
      gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,1,-1,-1,1,1,1]),gl.STATIC_DRAW);
      const pos=gl.getAttribLocation(program,'a_position');gl.enableVertexAttribArray(pos);gl.vertexAttribPointer(pos,2,gl.FLOAT,false,0,0);
      uniforms={};for(const name of ['u_resolution','u_time','u_level','u_tint','u_energy'])uniforms[name]=gl.getUniformLocation(program,name);
      gl.disable(gl.DEPTH_TEST);gl.disable(gl.BLEND);needsSize=true;return true;
    }catch{disposeGl();return false;}
  }
  function visible(){return !document.hidden&&focused&&!pane.hidden&&orb.getClientRects().length>0;}
  function pause(){orb.dataset.auraPaused='true';if(raf!==null){cancelAnimationFrame(raf);raf=null;}last=0;}
  function schedule(){
    if(!visible()){pause();return;}
    orb.dataset.auraPaused='false';
    if(raf===null)raf=requestAnimationFrame(draw);
  }
  function draw(now){
    raf=null;if(!visible()){pause();return;}
    const reduced=reduce?.matches===true;
    const state=stage.dataset.stage||'idle';const active=['listening','recording','speaking','thinking','synthesizing','transcribing','discord'].includes(state);
    // Bound fill-rate and refresh frequency; idle and reduced motion cost less.
    const interval=active?1000/30:1000/15;
    if(!needsSize&&last&&now-last<interval){if(!reduced)schedule();return;}
    if(last&&!reduced)clock=(clock+Math.min(.10,(now-last)/1000))%600;last=now;
    if(!initialize())return;
    try{
      if(needsSize){const rect=canvas.getBoundingClientRect();const dpr=Math.min(1.3,window.devicePixelRatio||1);const size=Math.min(256,Math.max(96,Math.round(Math.min(rect.width,rect.height)*dpr)));canvas.width=size;canvas.height=size;gl.viewport(0,0,size,size);needsSize=false;}
      const tint=['thinking','transcribing','synthesizing'].includes(state)?[.73,.63,.94]:state==='speaking'?[.65,.93,.82]:[.48,.88,.68];
      const level=Math.min(1,Math.max(0,Number(orb.dataset.level)||0));
      const energy=['muted','error'].includes(state)?.12:active?.9:.30;
      gl.uniform2f(uniforms.u_resolution,canvas.width,canvas.height);gl.uniform1f(uniforms.u_time,reduced?0:clock);gl.uniform1f(uniforms.u_level,reduced?0:level);gl.uniform3f(uniforms.u_tint,...tint);gl.uniform1f(uniforms.u_energy,energy);
      gl.drawArrays(gl.TRIANGLE_STRIP,0,4);if(!ready){ready=true;orb.dataset.shaderReady='true';}
      if(!reduced)schedule();
    }catch{disposeGl();pause();}
  }
  canvas.addEventListener('webglcontextlost',event=>{event.preventDefault();pause();disposeGl();orb.dataset.auraPaused=visible()?'false':'true';});
  canvas.addEventListener('webglcontextrestored',()=>{needsSize=true;schedule();});
  window.addEventListener('focus',()=>{focused=true;schedule();});window.addEventListener('blur',()=>{focused=false;pause();});
  document.addEventListener('visibilitychange',()=>{if(document.hidden)pause();else schedule();});
  if(typeof MutationObserver==='function')new MutationObserver(schedule).observe(pane,{attributes:true,attributeFilter:['hidden']});
  if(typeof ResizeObserver==='function')new ResizeObserver(()=>{needsSize=true;schedule();}).observe(orb);
  reduce?.addEventListener?.('change',()=>{needsSize=true;schedule();});
  schedule();
})();
