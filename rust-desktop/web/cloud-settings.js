'use strict';
(() => {
  // A fixed internal navigation only opens a user-facing, protected native
  // dialog. No configuration data or credentials cross this boundary, and
  // the existing renderer capability grants no new mutation commands.
  const events=window.__TAURI__?.event,invoke=window.__TAURI__?.core?.invoke;
  const panel=document.getElementById('cloud-settings');
  if(!events?.listen||!panel)return;
  const localMode=document.getElementById('cloud-mode-local'),autoMode=document.getElementById('cloud-mode-auto'),budget=document.getElementById('cloud-billing-select'),race=document.getElementById('cloud-race-select');
  const mode=document.getElementById('cloud-mode'),list=document.getElementById('cloud-provider-list'),
    status=document.getElementById('cloud-status'),lastRoute=document.getElementById('cloud-last-route'),
    open=document.getElementById('open-settings');
  const dialogs=new Set(['refresh','local','automatic','free-only','potentially-paid','race-on','race-off']);
  const providers=new Map([['gemini','Google Gemini'],['groq','Groq'],['cloudflare','Cloudflare Workers AI'],['openrouter','OpenRouter'],['cohere','Cohere (evaluation or paid)'],['openai','OpenAI'],['anthropic','Anthropic Claude'],['nvidia','NVIDIA NIM'],['custom','Custom OpenAI-compatible']]);
  for(const p of providers.keys()){for(const verb of ['enable','disable','forget','verify'])dialogs.add(verb+'/'+p);}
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
    const isCloud=Boolean(data.settings.cloudAutomatic);
    mode.textContent='Mode: '+(isCloud?'Cloud Automatic':'Local Only')+' · '+(data.settings.freeOnly?'Free models only':'Explicitly enabled paid or custom models permitted');
    const paintMode=(button,active)=>{if(!button)return;button.className='button cloud-mode-choice'+(active?' is-active':'');button.setAttribute?.('aria-pressed',String(active));};
    paintMode(localMode,!isCloud);paintMode(autoMode,isCloud);
    budget.checked=Boolean(data.settings.freeOnly);if(race)race.checked=data.settings.raceFree!==false;
    lastRoute.textContent='Last used: '+(data.lastRoute||'Local')+(Number.isFinite(data.firstTextMs)?' · First text: '+data.firstTextMs+' ms':'')+(Number.isFinite(data.attemptMs)?' · Cloud attempt: '+data.attemptMs+' ms':'');
    list.replaceChildren();
    const viewFor=config=>data.providers.find(v=>v.provider===config.provider);
    // Bound cards are always grouped above unused providers. Within that
    // group active cards come first; priority gives a stable useful order.
    const sorted=[...data.settings.providers].sort((a,b)=>Number(!!viewFor(b)?.hasKey)-Number(!!viewFor(a)?.hasKey)||Number(!!(b.enabled&&viewFor(b)?.hasKey))-Number(!!(a.enabled&&viewFor(a)?.hasKey))||a.priority-b.priority);
    for(const config of sorted){
      const id=String(config.provider).toLowerCase();if(!providers.has(id))continue;
      const view=data.providers.find(v=>v.provider===config.provider);
      const state=view?.hasKey?(config.enabled?'active':'bound'):'unbound';
      const card=elem('div',null,'cloud-provider-card cloud-provider-'+state);const header=elem('div',null,'cloud-provider-header');header.append(elem('h4',view?.name||providers.get(id)),elem('span',state==='active'?'Enabled':state==='bound'?'Key saved · Disabled':'Not configured','cloud-provider-badge'));card.append(header);
      card.append(elem('p',(view?.hasKey?'Key saved in Windows':'No key')+(view?.status?' · '+view.status:''),'detail'));
      card.append(elem('p','Model: '+(config.model||'Not configured')+' · Priority: '+config.priority,'detail'));
      card.append(elem('p',view?.verifiedPlan||'Plan unknown','device-note'));
      if(config.accountOrEndpoint)card.append(elem('p',config.accountOrEndpoint,'device-note'));
      const actions=elem('div',null,'button-group');
      const configure=elem('button',view?.hasKey?'Edit provider':'Configure provider','button button-secondary');configure.type='button';
      const editor=elem('div',null,'cloud-provider-editor');editor.hidden=true;
      const field=(labelText,type,value)=>{const label=elem('label',labelText);const input=elem('input');input.type=type;input.value=value||'';label.append(input);editor.append(label);return input;};
      const model=field('Model ID','text',config.model),priority=field('Priority (lower first)','number',String(config.priority));priority.min='0';priority.max='100';
      const endpoint=(id==='cloudflare'||id==='custom')?field(id==='cloudflare'?'Account ID':'HTTPS chat completions URL','text',config.accountOrEndpoint):null;
      const key=field(view?.hasKey?'API key (leave empty to keep saved key)':'API key','password','');key.autocomplete='off';key.spellcheck=false;key.maxLength=1024;
      const showKey=elem('button','Show key','button button-secondary');showKey.type='button';
      showKey.addEventListener('click',()=>{const reveal=key.type==='password';key.type=reveal?'text':'password';showKey.textContent=reveal?'Hide key':'Show key';key.focus?.();});editor.append(showKey);
      const freeLabel=elem('label',null,'call-sounds-setting');const free=elem('input');free.type='checkbox';free.checked=Boolean(config.freeAccountConfirmed);freeLabel.append(free,elem('span','I confirm this provider account is free or zero-spend, with auto-recharge disabled.'));editor.append(freeLabel);
      const save=elem('button','Save provider','button button-primary');save.type='button';const cancel=elem('button','Cancel','button button-secondary');cancel.type='button';
      const editorActions=elem('div',null,'button-group');editorActions.append(save,cancel);editor.append(editorActions);
      configure.addEventListener('click',()=>{editor.hidden=!editor.hidden;if(editor.hidden){key.value='';key.type='password';showKey.textContent='Show key';}else key.focus?.();});
      cancel.addEventListener('click',()=>{key.value='';key.type='password';showKey.textContent='Show key';editor.hidden=true;});
      save.addEventListener('click',async()=>{
        if(!invoke){status.textContent='Provider setup unavailable.';return;}
        if(!key.value&&!view?.hasKey){status.textContent='Enter the API key first.';return;}
        const rank=Number(priority.value);if(!Number.isInteger(rank)||rank<0||rank>100){status.textContent='Priority must be from 0 to 100.';return;}
        save.disabled=true;status.textContent='Saving provider…';
        // Never persist, emit, or log credentials in the renderer; clear the
        // field before awaiting the narrowly scoped local native write.
        const payload={provider:id,model:model.value.trim(),accountOrEndpoint:endpoint?.value.trim()||'',priority:rank,apiKey:key.value.trim(),confirmFree:free.checked};key.value='';
        try{const snapshot=await invoke('cloud_save_provider',payload);payload.apiKey='';status.textContent='Provider saved.';paint(snapshot);}
        catch(error){payload.apiKey='';status.textContent=String(error).slice(0,320);save.disabled=false;}
      });
      actions.append(configure);
      if(config.enabled)actions.append(button('Disable','disable/'+id));
      else if(view?.hasKey)actions.append(button('Enable','enable/'+id));
      if(view?.hasKey){actions.append(button('Remove API key','forget/'+id));if(id==='openrouter')actions.append(button('Check quota','verify/'+id));}
      card.append(editor);
      card.append(actions);if(view?.portal)card.append(elem('p','Create or manage your key at '+view.portal,'device-note'));
      list.append(card);
    }
  }
  localMode?.addEventListener('click',()=>request('local'));
  autoMode?.addEventListener('click',()=>request('automatic'));
  budget?.addEventListener('change',()=>request(budget.checked?'free-only':'potentially-paid'));
  race?.addEventListener('change',()=>request(race.checked?'race-on':'race-off'));
  void events.listen('soulbot:cloud-state',event=>paint(event.payload));
  void events.listen('soulbot:cloud-status',event=>{status.textContent=String(event.payload||'').slice(0,320);});
  open?.addEventListener('click',()=>request('refresh'));
})();
