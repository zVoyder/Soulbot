'use strict';
(() => {
  // A fixed internal navigation only opens a user-facing, protected native
  // dialog. No configuration data or credentials cross this boundary, and
  // the existing renderer capability grants no new mutation commands.
  const events=window.__TAURI__?.event,invoke=window.__TAURI__?.core?.invoke;
  const panel=document.getElementById('cloud-settings');
  if(!events?.listen||!panel)return;
  const localMode=document.getElementById('cloud-mode-local'),autoMode=document.getElementById('cloud-mode-auto'),budget=document.getElementById('cloud-billing-select');
  const mode=document.getElementById('cloud-mode'),list=document.getElementById('cloud-provider-list'),
    status=document.getElementById('cloud-status'),lastRoute=document.getElementById('cloud-last-route'),
    open=document.getElementById('open-settings');
  const dialogs=new Set(['refresh','local','automatic','free-only','potentially-paid','chatgpt-connect','chatgpt-reconnect','chatgpt-sign-out','chatgpt-clear-pending','chatgpt-models','chatgpt-usage','chatgpt-connection','chatgpt-use','chatgpt-welcome-dismiss']);
  const providers=new Map([['gemini','Google Gemini'],['groq','Groq'],['cloudflare','Cloudflare Workers AI'],['openrouter','OpenRouter'],['cohere','Cohere (evaluation or paid)'],['openai','OpenAI'],['anthropic','Anthropic Claude'],['nvidia','NVIDIA NIM'],['custom','Custom OpenAI-compatible']]);
  for(const p of providers.keys()){for(const verb of ['enable','disable','forget','verify','move-up','move-down'])dialogs.add(verb+'/'+p);}
  for(const verb of ['disable','move-up','move-down'])dialogs.add(verb+'/chatGptPlan');
  const rankTie=[...providers.keys(),'chatgptplan'];
  const request=action=>{
    if(!dialogs.has(action)&&!/^chatgpt-(account|model)\/(0|[1-9][0-9]{0,2})$/.test(action))return;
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
  // Cards are rendered in exactly the native priority order, not grouped by
  // credential presence or enabled state. Accessible controls reorder a card
  // without touching its credentials, billing approval or enabled state.
  function priorityControls(id,name,index,total){
    const row=elem('div',null,'cloud-provider-priority');
    row.append(elem('span','Priority '+String(index+1)+' of '+String(total),'detail'));
    const up=button('Move up','move-up/'+id),down=button('Move down','move-down/'+id);
    up.disabled=index===0;down.disabled=index===total-1;
    up.setAttribute?.('aria-label','Move '+name+' up');down.setAttribute?.('aria-label','Move '+name+' down');
    row.append(up,down);return row;
  }
  function paintChatGPT(plan,config,index,total){
    const enabled=Boolean(config.enabled);
    const account=plan.accounts?.find(a=>a.index===plan.active);
    const connected=Boolean(plan.available&&account?.connected&&plan.selectedModel);
    const state=connected?(enabled?'active':'bound'):'unbound';
    const card=elem('div',null,'cloud-provider-card cloud-provider-'+state);
    const header=elem('div',null,'cloud-provider-header');
    header.append(elem('h4','ChatGPT plan'),elem('span',enabled?(connected?'Enabled':'Enabled, connection unavailable'):(connected?'Connected, disabled':'Not connected'),'cloud-provider-badge'));
    card.append(header,priorityControls('chatGptPlan','ChatGPT plan',index,total));
    card.append(elem('p','Sign in with ChatGPT to use eligible requests from your ChatGPT plan. It takes its saved place in Cloud Automatic for personal desktop requests only; Discord uses other authorized providers. Identity and credentials stay on this PC. Only authorized personal voice transcript and relevant context are sent to OpenAI. No raw audio, API key, or access to ChatGPT chats. Manage usage and revoke access in ChatGPT settings; disable local History or Memory separately.','detail'));
    card.append(elem('p',plan.message||'','device-note'));
    if(enabled&&plan.routingStatus&&plan.routingStatus!=='available to try')card.append(elem('p',plan.routingStatus,'feedback'));
    if(!plan.available){
      if(enabled)card.append(button('Disable','disable/chatGptPlan'));
      list.append(card);return;
    }
    if(plan.accounts?.length){
      const label=elem('label','ChatGPT account');const select=elem('select');
      for(const row of plan.accounts){const option=elem('option',row.label+(row.connected?'':' · Sign-in required'));option.value=String(row.index);select.append(option);}
      select.value=String(plan.active??'');select.addEventListener('change',()=>request('chatgpt-account/'+select.value));label.append(select);card.append(label);
    }
    if(account?.connected){
      const modelLabel=elem('label','Available ChatGPT model');const select=elem('select');
      for(let i=0;i<plan.models.length;i++){const m=plan.models[i],option=elem('option',m.displayName);option.value=String(i);select.append(option);}
      select.value=String(plan.models.findIndex(m=>m.slug===plan.selectedModel));select.disabled=!plan.models.length;select.addEventListener('change',()=>request('chatgpt-model/'+select.value));modelLabel.append(select);card.append(modelLabel);
    }
    const actions=elem('div',null,'button-group');
    const connect=button('Continue with ChatGPT','chatgpt-connect');connect.setAttribute?.('data-oai-siwc-button','');actions.append(connect);
    if(plan.pendingRegistration)actions.append(button('Clear incomplete connection','chatgpt-clear-pending'));
    if(account){actions.append(button(account.connected?'Reconnect account':account.permissionMissing?'Enable ChatGPT plan usage':'Sign in again','chatgpt-reconnect'));}
    if(account?.connected)actions.append(button('Refresh models','chatgpt-models'));
    if(enabled){actions.append(button('Disable','disable/chatGptPlan'));if(connected&&plan.routingStatus&&plan.routingStatus!=='available to try')actions.append(button('Retry ChatGPT plan','chatgpt-use'));}
    else if(connected)actions.append(button('Enable provider','chatgpt-use'));
    if(account?.connected||account?.permissionMissing)actions.append(button('Sign out','chatgpt-sign-out'));
    actions.append(button('Manage usage','chatgpt-usage'));actions.append(button('Connection help','chatgpt-connection'));card.append(actions);list.append(card);
    if(plan.firstUse){const modal=document.getElementById('chatgpt-plan-welcome');if(modal?.showModal&&!modal.open)modal.showModal();}
  }
  const dismissWelcome=()=>{document.getElementById('chatgpt-plan-welcome')?.close?.();request('chatgpt-welcome-dismiss');};
  document.getElementById('chatgpt-plan-welcome-dismiss')?.addEventListener('click',dismissWelcome);
  document.getElementById('chatgpt-plan-welcome')?.addEventListener('cancel',e=>{e.preventDefault();dismissWelcome();});
  function paint(data){
    if(!data?.settings||!Array.isArray(data.providers))return;
    panel.hidden=false;
    const isCloud=Boolean(data.settings.cloudAutomatic),legacyPlanOnly=isCloud&&data.settings.preferredProvider==='chatGptPlan';
    mode.textContent=legacyPlanOnly?'Legacy ChatGPT-only routing is preserved. Select Cloud Automatic to activate ordered fallback.':'Mode: '+(isCloud?'Cloud Automatic':'Local Only')+' · '+(data.settings.freeOnly?'Free API models only':'Explicitly enabled paid or custom API models permitted');
    const paintMode=(button,active)=>{if(!button)return;button.className='button cloud-mode-choice'+(active?' is-active':'');button.setAttribute?.('aria-pressed',String(active));};
    paintMode(localMode,!isCloud);paintMode(autoMode,isCloud&&!legacyPlanOnly);
    budget.checked=Boolean(data.settings.freeOnly);
    lastRoute.textContent='Last used: '+(data.lastRoute||'Local')+(Number.isFinite(data.firstTextMs)?' · First text: '+data.firstTextMs+' ms':'')+(Number.isFinite(data.attemptMs)?' · Cloud attempt: '+data.attemptMs+' ms':'');
    list.replaceChildren();
    const sorted=[...data.settings.providers].sort((a,b)=>a.priority-b.priority||rankTie.indexOf(String(a.provider).toLowerCase())-rankTie.indexOf(String(b.provider).toLowerCase()));
    for(let index=0;index<sorted.length;index++){
      const config=sorted[index],id=String(config.provider).toLowerCase();
      if(id==='chatgptplan'){paintChatGPT(data.chatgptPlan||{},config,index,sorted.length);continue;}
      if(!providers.has(id))continue;
      const view=data.providers.find(v=>v.provider===config.provider);
      const state=view?.hasKey?(config.enabled?'active':'bound'):'unbound';
      const card=elem('div',null,'cloud-provider-card cloud-provider-'+state);const header=elem('div',null,'cloud-provider-header');header.append(elem('h4',view?.name||providers.get(id)),elem('span',state==='active'?'Enabled':state==='bound'?'Key saved · Disabled':'Not configured','cloud-provider-badge'));card.append(header,priorityControls(id,view?.name||providers.get(id),index,sorted.length));
      card.append(elem('p',(view?.hasKey?'Key saved in Windows':'No key')+(view?.status?' · '+view.status:''),'detail'));
      card.append(elem('p','Model: '+(config.model||'Not configured'),'detail'));
      card.append(elem('p',view?.verifiedPlan||'Plan unknown','device-note'));
      if(config.accountOrEndpoint)card.append(elem('p',config.accountOrEndpoint,'device-note'));
      const actions=elem('div',null,'button-group');
      const configure=elem('button',view?.hasKey?'Edit provider':'Configure provider','button button-secondary');configure.type='button';
      const editor=elem('div',null,'cloud-provider-editor');editor.hidden=true;
      const field=(labelText,type,value)=>{const label=elem('label',labelText);const input=elem('input');input.type=type;input.value=value||'';label.append(input);editor.append(label);return input;};
      const model=field('Model ID','text',config.model);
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
        // Priority is changed only by the explicit card move controls.
        const rank=config.priority;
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
  void events.listen('soulbot:cloud-state',event=>paint(event.payload));
  void events.listen('soulbot:cloud-status',event=>{status.textContent=String(event.payload||'').slice(0,320);});
  open?.addEventListener('click',()=>request('refresh'));
})();
