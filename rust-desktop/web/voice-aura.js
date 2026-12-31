'use strict';
(() => {
  const orb=document.getElementById('voice-orb');
  const canvas=document.getElementById('voice-aura-canvas');
  const stage=document.getElementById('talk-stage');
  const pane=document.getElementById('screen-talk');
  if(!orb||!canvas||!stage||!pane)return;

  const VERTEX=`attribute vec2 a_position;
  void main(){gl_Position=vec4(a_position,0.0,1.0);}`;
  // A shaded spherical surface viewed orthographically, not a noise cloud.
  // Three smooth, moving waves on the surface normal describe the
  // translucent color flow. The outside is truly transparent premultiplied
  // RGBA, including RGB=0 whenever alpha=0.
  const FRAGMENT=`#ifdef GL_FRAGMENT_PRECISION_HIGH
  precision highp float;
  #else
  precision mediump float;
  #endif
  uniform vec2 u_resolution;
  uniform float u_time;
  uniform float u_level;
  uniform vec3 u_tint;
  uniform float u_energy;
  void main(){
    vec2 p=(gl_FragCoord.xy/u_resolution-.5)*2.0;
    float r=length(p);
    if(r>=.98){gl_FragColor=vec4(0.0);return;}
    float t=u_time*.4;
    float radius=.65+.024*u_energy+.055*u_level+.009*sin(t);
    // A broad opacity falloff forms a luminous volume, not a cut-out
    // disc. The solid-looking interior keeps its spherical shading while
    // its silhouette breathes softly into the surrounding atmosphere.
    float softInner=radius*.76;
    float softOuter=min(.94,radius+.145);
    float body=1.0-smoothstep(softInner,softOuter,r);
    vec2 q=p/radius;
    float z=sqrt(max(0.0,1.0-dot(q,q)));
    vec3 n=vec3(q*min(1.0,1.0/max(length(q),.001)),z);
    // Flow follows the curvature of the sphere. Broad, interlocking
    // ribbons are deliberately low-frequency so this reads as glass/light,
    // not cloudy speckle, and remains coherent even in a small viewport.
    float fold=sin(3.2*n.x+2.7*n.y+2.5*n.z+t);
    float flow=.5+.5*sin(5.2*n.y-3.1*n.x+2.2*n.z+1.25*fold-t);
    float ribbon=smoothstep(.16,.88,flow);
    float counter=.5+.5*sin(4.0*n.x+1.6*n.y-2.4*n.z+sin(3.4*n.y+t)+t);
    vec3 deep=mix(vec3(.035,.075,.085),u_tint*.32,.75);
    vec3 cool=mix(u_tint,vec3(.25,.68,.85),.40);
    vec3 warm=mix(u_tint,vec3(.85,1.0,.90),.22);
    vec3 material=mix(deep,mix(cool,warm,counter),.32+.51*ribbon);
    // Directional lighting and a subdued Fresnel glow describe the
    // sphere without drawing a bright hard outline around its limb.
    float ndl=max(0.0,dot(n,normalize(vec3(-.57,.65,.73))));
    float shade=.48+.51*ndl;
    float fresnel=pow(1.0-clamp(z,0.0,1.0),2.1);
    float specular=pow(ndl,8.0)*(.12+.09*counter);
    vec3 surface=material*shade+warm*specular;
    float limb=fresnel*(1.0-smoothstep(.72,1.12,r/radius));
    surface=mix(surface,warm,.12*limb+.09*limb*ribbon);
    // Keep the mascot readable over a dark, shaded core. Near the outer
    // edge let color and opacity merge into the same diffuse halo instead
    // of outlining the radius, which would reveal the sphere's hard edge.
    surface*=mix(.70,1.0,smoothstep(.08,.67,r/radius));
    surface+=u_tint*.055*u_energy;
    vec3 haloColor=mix(cool,warm,.35)*.83;
    surface=mix(surface,haloColor,smoothstep(.72,1.24,r/radius)*.64);
    float bodyAlpha=body*(.76+.12*u_energy+.05*u_level);
    float spread=max(0.0,r-radius*.48)/(.30+.032*u_energy+.022*u_level);
    float halo=exp(-spread*spread)*(.23+.10*u_energy+.07*u_level);
    halo*=1.0-smoothstep(.82,.98,r);
    float haloAlpha=(1.0-body)*halo;
    float alpha=clamp(bodyAlpha+haloAlpha,0.0,.98);
    vec3 rgb=clamp(surface,0.0,1.0)*bodyAlpha+haloColor*haloAlpha;
    gl_FragColor=vec4(min(rgb,vec3(alpha)),alpha);
  }`;

  const reduce=window.matchMedia?.('(prefers-reduced-motion: reduce)');
  let focused=typeof document.hasFocus==='function'?document.hasFocus():true;
  let gl,program,vertex,fragment,buffer,uniforms;
  let raf=null,last=null,clock=0,needsSize=true,ready=false,failed=false,lost=false;

  // Inline guard survives CSS races and ANGLE compositing quirks. The CSS
  // fallback remains visible until an actual alpha-capable frame is verified.
  canvas.style.visibility='hidden';
  canvas.style.backgroundColor='transparent';
  canvas.style.clipPath='circle(49.5% at 50% 50%)';

  function shaderReady(value){
    ready=value;
    canvas.style.visibility=value?'visible':'hidden';
    if(value)orb.dataset.shaderReady='true';else delete orb.dataset.shaderReady;
  }
  function stopFrames(){
    if(raf!==null){cancelAnimationFrame(raf);raf=null;}
    last=null;
  }
  function disposeGl(skipDelete=false){
    shaderReady(false);
    if(gl&&!skipDelete){try{
      if(buffer)gl.deleteBuffer(buffer);
      if(program)gl.deleteProgram(program);
      if(vertex)gl.deleteShader(vertex);
      if(fragment)gl.deleteShader(fragment);
    }catch{}}
    gl=program=vertex=fragment=buffer=uniforms=null;
    needsSize=true;
  }
  function compile(kind,source){
    const shader=gl.createShader(kind);
    if(!shader)throw Error('Aura shader unavailable');
    gl.shaderSource(shader,source);gl.compileShader(shader);
    if(!gl.getShaderParameter(shader,gl.COMPILE_STATUS)){gl.deleteShader(shader);throw Error('Aura shader unavailable');}
    return shader;
  }
  function checkGl(){
    if(gl.isContextLost()||gl.getError()!==gl.NO_ERROR)throw Error('Aura context unavailable');
  }
  function initialize(){
    if(gl&&program)return;
    gl=canvas.getContext('webgl',{
      alpha:true,premultipliedAlpha:true,antialias:false,depth:false,stencil:false,
      powerPreference:'low-power',
      // A tiny 256-square buffer can safely retain its last valid pixels
      // between throttled frames; no undefined opaque composite on skips.
      preserveDrawingBuffer:true
    });
    if(!gl)throw Error('Aura context unavailable');
    const attributes=gl.getContextAttributes();
    if(!attributes?.alpha||!attributes.premultipliedAlpha)throw Error('Aura transparency unavailable');
    vertex=compile(gl.VERTEX_SHADER,VERTEX);fragment=compile(gl.FRAGMENT_SHADER,FRAGMENT);
    program=gl.createProgram();if(!program)throw Error('Aura program unavailable');
    gl.attachShader(program,vertex);gl.attachShader(program,fragment);gl.linkProgram(program);
    if(!gl.getProgramParameter(program,gl.LINK_STATUS))throw Error('Aura shader unavailable');
    gl.useProgram(program);buffer=gl.createBuffer();if(!buffer)throw Error('Aura buffer unavailable');
    gl.bindBuffer(gl.ARRAY_BUFFER,buffer);
    gl.bufferData(gl.ARRAY_BUFFER,new Float32Array([-1,-1,1,-1,-1,1,1,1]),gl.STATIC_DRAW);
    const pos=gl.getAttribLocation(program,'a_position');
    if(pos<0)throw Error('Aura vertex unavailable');
    gl.enableVertexAttribArray(pos);gl.vertexAttribPointer(pos,2,gl.FLOAT,false,0,0);
    uniforms={};
    for(const name of ['u_resolution','u_time','u_level','u_tint','u_energy']){
      uniforms[name]=gl.getUniformLocation(program,name);
      if(uniforms[name]===null)throw Error('Aura uniform unavailable');
    }
    gl.disable(gl.DEPTH_TEST);gl.disable(gl.BLEND);
    gl.clearColor(0,0,0,0);checkGl();needsSize=true;
  }
  function visible(){return !document.hidden&&focused&&!pane.hidden&&orb.getClientRects().length>0;}
  function pause(){
    stopFrames();shaderReady(false);orb.dataset.auraPaused='true';
  }
  function fallback(){
    stopFrames();disposeGl(lost);failed=true;
    orb.dataset.auraPaused=visible()?'false':'true';
  }
  function schedule(){
    if(!visible()){pause();return;}
    orb.dataset.auraPaused='false';
    if(!lost&&!failed&&raf===null)raf=requestAnimationFrame(draw);
  }
  function resume(){
    // Retry once on an actual foreground/pane activation, not on every
    // frame, level event, or resize of an unsupported graphics driver.
    if(!lost)failed=false;
    schedule();
  }
  function verifyFrame(size){
    // Read only eight pixels on initialization/resize/resume, never per
    // animation frame. An opaque/blank surface or abrupt disc must not
    // hide the softer CSS fallback. Corners need all premultiplied lanes 0.
    const pixel=new Uint8Array(4);
    for(const [x,y] of [[0,0],[size-1,0],[0,size-1],[size-1,size-1]]){
      gl.readPixels(x,y,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
      if(pixel.some(v=>v!==0))throw Error('Aura canvas is not transparent');
    }
    const mid=Math.floor(size/2);
    gl.readPixels(mid,mid,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
    if(pixel[3]<32||pixel[3]===255||pixel[0]+pixel[1]+pixel[2]<12||
       pixel[0]>pixel[3]+1||pixel[1]>pixel[3]+1||pixel[2]>pixel[3]+1)throw Error('Aura canvas is blank or opaque');
    const radial=[];
    for(const radius of [.48,.72,.87]){
      gl.readPixels(Math.min(size-1,Math.floor(size*(.5+radius*.5))),mid,1,1,gl.RGBA,gl.UNSIGNED_BYTE,pixel);
      if(pixel[3]===255||pixel[0]>pixel[3]+1||pixel[1]>pixel[3]+1||pixel[2]>pixel[3]+1)throw Error('Aura edge is opaque');
      radial.push(pixel[3]);
    }
    // A broad middle-opacity belt and a dim outer glow, not an abrupt
    // transition from opaque sphere to empty background.
    if(radial[0]<40||radial[1]<8||radial[0]-radial[1]<8||
       radial[1]-radial[2]<3)throw Error('Aura edge is not feathered');
    checkGl();
  }
  function draw(now){
    raf=null;if(!visible()){pause();return;}
    if(lost||failed)return;
    const reduced=reduce?.matches===true;
    const state=stage.dataset.stage||'idle';
    const active=['listening','recording','speaking','thinking','synthesizing','transcribing','discord'].includes(state);
    const interval=active?1000/30:1000/12;
    if(ready&&!needsSize&&last!==null&&now-last<interval){
      if(!reduced)schedule();
      return;
    }
    if(last!==null&&!reduced)clock=(clock+Math.min(.12,(now-last)/1000))%(2*Math.PI/.4);
    last=now;
    try{
      initialize();
      if(needsSize){
        shaderReady(false);
        const rect=canvas.getBoundingClientRect();
        const extent=Math.min(rect.width,rect.height);
        if(!Number.isFinite(extent)||extent<=0){stopFrames();return;}
        const dpr=Math.min(1.3,Math.max(1,window.devicePixelRatio||1));
        const size=Math.min(256,Math.max(64,Math.round(extent*dpr)));
        canvas.width=size;canvas.height=size;
        if(gl.drawingBufferWidth!==size||gl.drawingBufferHeight!==size)throw Error('Aura framebuffer unavailable');
        gl.viewport(0,0,size,size);needsSize=false;
      }
      const tint=['thinking','transcribing','synthesizing'].includes(state)?[.73,.63,.94]:state==='speaking'?[.65,.93,.82]:[.48,.88,.68];
      const level=Math.min(1,Math.max(0,Number(orb.dataset.level)||0));
      const energy=['muted','error'].includes(state)?.12:active?.9:.30;
      gl.uniform2f(uniforms.u_resolution,canvas.width,canvas.height);
      gl.uniform1f(uniforms.u_time,reduced?0:clock);
      gl.uniform1f(uniforms.u_level,reduced?0:level);
      gl.uniform3f(uniforms.u_tint,...tint);
      gl.uniform1f(uniforms.u_energy,energy);
      gl.clear(gl.COLOR_BUFFER_BIT);
      gl.drawArrays(gl.TRIANGLE_STRIP,0,4);checkGl();
      if(!ready){verifyFrame(canvas.width);shaderReady(true);}
      if(!reduced)schedule();
    }catch{fallback();}
  }

  canvas.addEventListener('webglcontextlost',event=>{
    event.preventDefault();lost=true;stopFrames();disposeGl(true);
    orb.dataset.auraPaused=visible()?'false':'true';
  });
  canvas.addEventListener('webglcontextrestored',()=>{
    lost=false;failed=false;needsSize=true;schedule();
  });
  window.addEventListener('focus',()=>{focused=true;resume();});
  window.addEventListener('blur',()=>{focused=false;pause();});
  document.addEventListener('visibilitychange',()=>{if(document.hidden)pause();else resume();});
  if(typeof MutationObserver==='function'){
    new MutationObserver(()=>{if(pane.hidden)pause();else resume();}).observe(pane,{attributes:true,attributeFilter:['hidden']});
    new MutationObserver(()=>{if(reduce?.matches===true){last=null;schedule();}}).observe(stage,{attributes:true,attributeFilter:['data-stage']});
  }
  if(typeof ResizeObserver==='function')new ResizeObserver(()=>{
    needsSize=true;shaderReady(false);schedule();
  }).observe(orb);
  reduce?.addEventListener?.('change',()=>{last=null;needsSize=true;shaderReady(false);schedule();});
  resume();
})();
