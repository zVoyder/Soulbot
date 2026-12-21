const { contextBridge, ipcRenderer } = require('electron');
function subscribe(channel, listener, map){
  if(typeof listener!=='function')throw new TypeError('Expected listener');
  const callback=(_event,value)=>listener(map(value));
  ipcRenderer.on(channel,callback);
  return ()=>ipcRenderer.removeListener(channel,callback);
}
contextBridge.exposeInMainWorld('soulbot',Object.freeze({
  talk:({requestId,wav})=>ipcRenderer.invoke('soulbot:talk',{requestId,wav}),
  stop:({requestId,interrupt=false})=>ipcRenderer.invoke('soulbot:stop',{requestId,interrupt:interrupt===true}),
  onStatus:listener=>subscribe('soulbot:status',listener,event=>event),
  onStopListening:listener=>subscribe('soulbot:stop-listening',listener,()=>undefined),
}));
