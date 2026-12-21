'use strict';
(() => {
  const app = window.__TAURI__;
  if (!app?.core?.invoke || !app.event?.listen) return;
  let captureId = 0, version = 0;
  function listen(name, callback) {
    let disposed = false, detach;
    void app.event.listen(name, ({payload}) => { if (!disposed) callback(payload); })
      .then(release => { if (disposed) release(); else detach = release; }).catch(() => undefined);
    return () => { disposed = true; if (detach) detach(); };
  }
  window.soulbot = Object.freeze({
    async armCapture() {
      const current = ++version;
      const id = await app.core.invoke('capture_begin');
      if (current !== version) {
        await app.core.invoke('capture_end',{captureId:id});
        throw new Error('Talk was stopped.');
      }
      captureId = id;
    },
    async disarmCapture() {
      version += 1;
      const id = captureId;
      captureId = 0;
      if (id) await app.core.invoke('capture_end',{captureId:id});
    },
    async talk({wav,requestId}) {
      if (!captureId) throw new Error('Start Talk in the workspace first.');
      if (!(wav instanceof ArrayBuffer) || wav.byteLength > 384044) throw new Error('Invalid Talk audio.');
      const result = await app.core.invoke('talk',{captureId,requestId,wav:Array.from(new Uint8Array(wav))});
      return {...result, wav:Array.isArray(result.wav)?Uint8Array.from(result.wav):undefined};
    },
    async stop({requestId}) { await app.core.invoke('talk_interrupt',{requestId}); },
    onStatus(callback) { return listen('soulbot:status',callback); },
    onStopListening(callback) { return listen('soulbot:stop-listening',callback); },
  });
})();

