'use strict';
(() => {
  // A fixed internal navigation only opens a user-facing, protected native
  // dialog. No configuration data or credentials cross this boundary, and
  // the existing renderer capability grants no new mutation commands.
  const events=window.__TAURI__?.event;
  const panel=document.getElementById('cloud-settings');
  if(!events?.listen||!panel)return;
  const modeSelect=document.getElementById('cloud-mode-select'),budget=document.getElementById('cloud-billing-select');
  const mode=document.getElementById('cloud-mode'),list=document.getElementById('cloud-provider-list'),
    status=document.getElementById('cloud-status'),lastRoute=document.getElementById('cloud-last-route'),
    open=document.getElementById('open-settings');
  const dialogs=new Set(['refresh','local','automatic','free-only','potentially-paid']);
  const providers=new Map([['gemini','Google Gemini'],['groq','Groq'],['cloudflare','Cloudflare Workers AI'],['openrouter','OpenRouter'],['cohere','Cohere (evaluation or paid)'],['openai','OpenAI'],['anthropic','Anthropic Claude'],['nvidia','NVIDIA NIM'],['custom','Custom OpenAI-compatible']]);
  for(const p of providers.keys()){for(const verb of ['configure','disable','forget','verify','select'])dialogs.add(verb+'/'+p);}
  const request=action=>{
    if(!dialogs.has(action))return;
    // The Rust navigation callback rejects the navigation and opens only the
    // requested native dialog; the renderer never writes settings or keys.
    if(action!=='refresh')status.textContent='Applying settings…';
    window.location.href=new URL('/cloud-dialog/'+action,window.location.href).href;
  };
  const elem=(tag,text,klass)=>{const e=document.createElement(tag);if(text)e.textContent=text;if(klass)e.className=klass;return e;};
  function button(label,action){
    const b=elem('button',label,'button button-secondary');b.type='button';
    b.addEventListener('click',()=>request(action));return b;
  }
  function paint(data){
    if(!data?.settings||!Array.isArray(data.providers))return;
    panel.hidden=false;
    const selected=data.settings.cloudAutomatic?(data.settings.preferredProvider?'select/'+String(data.settings.preferredProvider).toLowerCase():'automatic'):'local';
    mode.textContent='Mode: '+(selected==='local'?'Local Only':selected==='automatic'?'Cloud Automatic':providers.get(selected.slice(7)))+' · '+(data.settings.freeOnly?'Free models only':'Explicitly enabled paid or custom models permitted');
    modeSelect.replaceChildren();
    for(const [value,label] of [['local','Local Only'],['automatic','Cloud Automatic']]){const e=elem('option',label);e.value=value;modeSelect.append(e);}
    for(const config of data.settings.providers){const id=String(config.provider).toLowerCase(),view=data.providers.find(v=>v.provider===config.provider);if(config.enabled&&view?.hasKey){const e=elem('option',providers.get(id));e.value='select/'+id;modeSelect.append(e);}}
    modeSelect.value=selected;budget.checked=Boolean(data.settings.freeOnly);
    lastRoute.textContent='Last used: '+(data.lastRoute||'Local');
    list.replaceChildren();
    for(const config of data.settings.providers){
      const id=String(config.provider).toLowerCase();if(!providers.has(id))continue;
      const view=data.providers.find(v=>v.provider===config.provider);
      const card=elem('div',null,'cloud-provider-card');card.append(elem('h4',view?.name||providers.get(id)));
      card.append(elem('p',(config.enabled?'Enabled':'Disabled')+' · '+(view?.hasKey?'Key saved in Windows':'No key')+' · '+(view?.status||''),'detail'));
      card.append(elem('p','Model: '+(config.model||'Not configured')+' · Priority: '+config.priority,'detail'));
      card.append(elem('p',view?.verifiedPlan||'Plan unknown','device-note'));
      if(config.accountOrEndpoint)card.append(elem('p',config.accountOrEndpoint,'device-note'));
      const actions=elem('div',null,'button-group');
      actions.append(button(view?.hasKey?'Configure / replace API key':'Configure provider','configure/'+id));
      if(config.enabled)actions.append(button('Disable','disable/'+id));
      if(view?.hasKey){
        actions.append(button('Remove API key','forget/'+id));
        if(id==='openrouter')actions.append(button('Check quota','verify/'+id));
      }
      card.append(actions);if(view?.portal)card.append(elem('p','Create or manage your key at '+view.portal,'device-note'));
      list.append(card);
    }
  }
  modeSelect?.addEventListener('change',()=>request(modeSelect.value));
  budget?.addEventListener('change',()=>request(budget.checked?'free-only':'potentially-paid'));
  void events.listen('soulbot:cloud-state',event=>paint(event.payload));
  void events.listen('soulbot:cloud-status',event=>{status.textContent=String(event.payload||'').slice(0,320);});
  open?.addEventListener('click',()=>request('refresh'));
})();
