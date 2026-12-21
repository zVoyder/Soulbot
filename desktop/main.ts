import {app,BrowserWindow,ipcMain,Menu,nativeImage,session,Tray} from 'electron';
import {readFileSync} from 'node:fs';
import {isAbsolute,join} from 'node:path';
import {pathToFileURL} from 'node:url';
import {DesktopTalk} from '../src/desktop-talk.ts';
import {LocalRuntime} from '../src/local-runtime.ts';

type LocalProfile = {runtime:ConstructorParameters<typeof LocalRuntime>[0]; soul?:string};
let window:BrowserWindow|null=null;
let tray:Tray|null=null;
let stopping=false;
let profile:LocalProfile|undefined;
const page=join(app.getAppPath(),'desktop','index.html');
const pageUrl=pathToFileURL(page).href;

function readLocalProfile():LocalProfile {
  const given=process.env.SOULBOT_DEV_CONFIG;
  if(given&&!isAbsolute(given))throw Error('SOULBOT_DEV_CONFIG must be an absolute path.');
  const file=given ?? join(app.getPath('userData'),'engine-paths.json');
  let raw:string;
  try {raw=readFileSync(file,'utf8');}
  catch {throw Error('Local engines are not configured. See the Windows development setup in the README.');}
  let parsed:LocalProfile;
  try {parsed=JSON.parse(raw);}
  catch {throw Error('The local engine configuration is not valid JSON.');}
  if(!parsed||typeof parsed!=='object'||!parsed.runtime||(parsed.soul!==undefined&&typeof parsed.soul!=='string'))throw Error('The local engine configuration is incomplete.');
  return parsed;
}

const talk=new DesktopTalk({
  runtime:()=>{profile=readLocalProfile();return new LocalRuntime(profile.runtime);},
  soul:()=>profile?.soul??'You are Soulbot, a local voice companion. Answer the newest request briefly, in the speaker’s language.',
  notify:status=>{if(window&&!window.isDestroyed())window.webContents.send('soulbot:status',status);}
});

function showWindow(){
  if(window&&!window.isDestroyed()){if(window.isMinimized())window.restore();window.show();window.focus();return;}
  const opened=new BrowserWindow({width:1060,height:740,minWidth:580,minHeight:550,show:false,backgroundColor:'#101219',
    webPreferences:{preload:join(app.getAppPath(),'desktop','preload.cjs'),contextIsolation:true,nodeIntegration:false,sandbox:true}});
  window=opened;
  opened.webContents.setWindowOpenHandler(()=>({action:'deny'}));
  opened.webContents.on('will-navigate',event=>event.preventDefault());
  opened.webContents.on('render-process-gone',()=>{talk.stop();profile=undefined;});
  opened.once('ready-to-show',()=>opened.show());
  opened.on('closed',()=>{talk.stop();profile=undefined;if(window===opened)window=null;});
  void opened.loadFile(page).catch(()=>{opened.destroy();});
}

function isAppFrame(event:Electron.IpcMainInvokeEvent){
  const frame=event.senderFrame;
  return !!window&&!window.isDestroyed()&&event.sender===window.webContents&&!!frame&&frame.url===pageUrl&&frame.parent===null;
}
function shutdownCapture(){
  talk.stop();profile=undefined;
  if(window&&!window.isDestroyed())window.webContents.send('soulbot:stop-listening');
}
if(!app.requestSingleInstanceLock()){app.quit();}
else {
  app.on('second-instance',showWindow);
  app.on('before-quit',()=>{stopping=true;shutdownCapture();tray?.destroy();tray=null;});
  app.on('window-all-closed',()=>{if(!tray&&!stopping)app.quit();});
  app.whenReady().then(()=>{
    const belongsToWindow=(contents:Electron.WebContents|null)=>!!contents&&contents===window?.webContents&&contents.getURL()===pageUrl;
    session.defaultSession.setPermissionCheckHandler((contents,permission,_origin,details)=>
      belongsToWindow(contents)&&permission==='media'&&details.mediaType==='audio');
    session.defaultSession.setPermissionRequestHandler((contents,permission,done,details)=>
      done(belongsToWindow(contents)&&permission==='media'&&('mediaTypes' in details)&&details.mediaTypes?.length===1&&details.mediaTypes[0]==='audio'));
    ipcMain.handle('soulbot:talk',(event,request:Parameters<DesktopTalk['talk']>[0])=>{
      if(!isAppFrame(event))throw Error('Unauthorized window.');
      return talk.talk(request);
    });
    ipcMain.handle('soulbot:stop',(event,request:{requestId?:unknown;interrupt?:unknown})=>{
      if(!isAppFrame(event)||!request||typeof request.requestId!=='string')throw Error('Invalid Stop request.');
      if(request.interrupt===true)talk.interrupt(request.requestId);
      else talk.stop(request.requestId);
    });
    try {
      const icon=nativeImage.createFromPath(join(app.getAppPath(),'desktop','tray.png'));
      if(!icon.isEmpty()){
        tray=new Tray(icon);tray.setToolTip('Soulbot');
        tray.setContextMenu(Menu.buildFromTemplate([
          {label:'Open Soulbot',click:showWindow},
          {label:'Stop listening',click:shutdownCapture},
          {type:'separator'},
          {label:'Quit Soulbot',click:()=>app.quit()},
        ]));
        tray.on('click',showWindow);
      }
    } catch {tray=null;}
    showWindow();
  }).catch(()=>app.quit());
}
