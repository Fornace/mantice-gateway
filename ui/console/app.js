import { providerToggle, setProviderEnabled } from '../shared/provider-toggle.js';
import { providerHealth } from './provider-health.js';
import { iconSvg } from '../shared/icons.js';
import { changeSort, filterRows, pageRows, pagerHtml, sortRows } from '../shared/data-table.js';
import { syncFilterSelect } from '../shared/filter-select.js';
import { externalPlugin, mountPlugins } from './plugins.js';

const app={stats:null,providers:[],models:[],routing:null,discovery:[],adapters:[],connected:false,authenticated:false,username:'',buildId:null};
const providerTableState={key:'requests',direction:'desc',page:1,query:''};
const inventoryTableState={key:'name',direction:'asc',page:1,query:'',kind:'all'};
let composer=null;
const pendingProviders = new Set();
let providerControls = null;
async function toggleProvider(event) {
  const control = event.target.closest('[data-toggle-provider]');
  if (!control || control.disabled) return;
  const provider = app.providers.find(item => item.id === control.dataset.toggleProvider);
  if (!provider || pendingProviders.has(provider.id)) return;
  const signal = providerControls.signal;
  const enabled = !provider.enabled;
  pendingProviders.add(provider.id);
  renderAll();
  try {
    await setProviderEnabled(api, provider.id, enabled);
    if (signal.aborted) return;
    provider.enabled = enabled;
    renderAll();
    await refreshAll();
  } catch (error) {
    if (!signal.aborted) toast(`Provider change failed: ${error.message}`);
  } finally {
    pendingProviders.delete(provider.id);
    if (!signal.aborted) renderAll();
  }
}
let adaptersUi=null, pluginsCleanup=null;
globalThis.MANTICE_PLUGINS = [...(globalThis.MANTICE_PLUGINS || []), externalPlugin];
import('/ui/console/providers.js').then(module=>{composer=module.mountProviders({api,refresh:refreshAll,toast,escapeHtml})}).catch(error=>console.error('provider composer unavailable',error));
import('/ui/console/adapters.js').then(module=>{adaptersUi=module.mountAdapters({app,api,refresh:refreshAll,toast,escapeHtml});adaptersUi.render()}).catch(error=>console.error('adapter controls unavailable',error));
const byId=id=>document.getElementById(id);
const number=value=>new Intl.NumberFormat(undefined,{notation:value>=100000?'compact':'standard',maximumFractionDigits:1}).format(value||0);
const usd=value=>new Intl.NumberFormat(undefined,{style:'currency',currency:'USD',maximumFractionDigits:6}).format(value||0);
const duration=seconds=>{if(!seconds)return 'Just started';const days=Math.floor(seconds/86400),hours=Math.floor(seconds%86400/3600),minutes=Math.floor(seconds%3600/60);return days?`${days}d ${hours}h`:hours?`${hours}h ${minutes}m`:`${minutes}m`};
const escapeHtml=value=>String(value).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;').replaceAll("'",'&#039;');

function toast(message){const element=byId('toast');element.textContent=message;element.classList.add('show');clearTimeout(toast.timer);toast.timer=setTimeout(()=>element.classList.remove('show'),2600)}
let activeView='';
function setView(view){
  const changed=activeView!==view;activeView=view;
  document.querySelectorAll('[data-page]').forEach(page=>page.classList.toggle('active',page.dataset.page===view));
  document.dispatchEvent(new CustomEvent('mantice:view-changed',{detail:{view}}));
  if(changed)window.scrollTo({top:0,behavior:'auto'});
}

async function api(path,options={}){
  const response=await fetch(path,{credentials:'same-origin',...options});
  if(response.status===401){location.assign(`/login?next=${encodeURIComponent(location.pathname+location.search)}`);throw new Error('Authentication required')}
  const contentType=response.headers.get('content-type')||'';
  const body=contentType.includes('application/json')?await response.json():await response.text();
  if(!response.ok){const message=body?.error?.message||body?.message||`${response.status} ${response.statusText}`;const error=new Error(message);error.details=body;throw error}
  return body;
}

async function refreshAll(showToast=false){
  if(!app.authenticated){if(showToast)toast('Sign in to load live configuration.');return}
  const button=byId('refreshButton');setRefreshBusy(button,true);if(button)button.disabled=true;
  try{
    const [stats,providers,models,routing,discovery,adapters]=await Promise.all([api('/admin/stats'),api('/admin/providers'),api('/v1/models'),api('/admin/routing'),api('/admin/discovery'),api('/admin/model-adapters')]);
    app.stats=stats;app.providers=providers.data||[];app.models=models.data||[];app.routing=routing;app.discovery=discovery.data||[];app.adapters=adapters.data||[];app.connected=true;
    const buildId=stats.build_id||'';
    if(app.buildId&&buildId&&app.buildId!==buildId){const update=byId('buildUpdate');if(update)update.hidden=false}
    app.buildId=buildId;
    renderAll();byId('configStatus').textContent=`${app.providers.length} accounts · ${(routing.deployments||[]).length} deployments · ${modelOptions().length} public names`;
    if(showToast)toast('Configuration loaded.');
  }catch(error){app.connected=false;byId('configStatus').textContent='Connection failed';toast(error.message)}finally{setRefreshBusy(byId('refreshButton'),false);if(button)button.disabled=false}
}

function setRefreshBusy(button,busy){
  if(!button)return;
  if(busy){button.dataset.busy='true';button.innerHTML=iconSvg('spinner')}
  else{delete button.dataset.busy;button.innerHTML=iconSvg('refresh')}
}

async function loadSession(){try{const session=await api('/session/status');if(!session.authenticated){location.assign(`/login?next=${encodeURIComponent(location.pathname+location.search)}`);return}app.authenticated=true;app.username=session.username||'';await refreshAll(false)}catch(_){}}

function providerState(provider,deploymentCount){
  const count=deploymentCount??(app.routing?.deployments||[]).filter(item=>item.provider_id===provider.id&&item.enabled).length;
  const health=providerHealth(provider,count);return [health.className,health.label];
}
function modelOptions(){
  const options=new Map();
  app.models.forEach(model=>options.set(model.id,{id:model.id,provider:model.owned_by||''}));
  if(!options.size)options.set('openai/default',{id:'openai/default',provider:''});
  return [...options.values()].sort((left,right)=>left.id.localeCompare(right.id));
}

function renderAll(){renderStats();renderProviders();adaptersUi?.render();renderRouting();renderSelectors();renderTraffic('dashboardTraffic');renderPreview()}
function renderStats(){
  const stats=app.stats||{};const requests=stats.requests||0;const successes=stats.successes||0;const successRate=requests?successes/requests:0;
  byId('metricRequests').textContent=number(requests);byId('metricUptime').textContent=duration(stats.uptime_seconds);
  byId('metricSuccess').textContent=requests?`${(successRate*100).toFixed(1)}%`:'—';byId('metricFailures').textContent=`${number(stats.failures)} failures · ${number(stats.failovers)} failovers`;
  byId('metricTokens').textContent=number(stats.total_tokens||(stats.input_tokens||0)+(stats.output_tokens||0));byId('metricTokenMix').textContent=`${number(stats.input_tokens)} input · ${number(stats.output_tokens)} output`;
  byId('metricLatency').textContent=`${number(stats.average_latency_ms)} ms`;byId('metricInflight').textContent=`${number(stats.inflight_requests)} inflight requests`;
}

function providerData(){
  const usage=app.stats?.provider_requests||{},deployments=app.routing?.deployments||[];
  return app.providers.map(provider=>{
    const providerDeployments=deployments.filter(deployment=>deployment.provider_id===provider.id),count=providerDeployments.length,[stateClass,stateLabel]=providerState(provider,providerDeployments.filter(deployment=>deployment.enabled).length),latency=provider.ewma_micros?Math.round(provider.ewma_micros/1000):0;
    return {...provider,count,stateClass,stateLabel,latency,requests:Number(usage[provider.id]||0),stateRank:{bad:2,warn:1,ok:0}[stateClass]||0};
  });
}
function providerRows(compact=false,selected=null){
  if(!app.providers.length)return `<tr><td colspan="${compact?5:9}" class="empty">No providers loaded</td></tr>`;
  const rows=selected||providerData();
  if(!rows.length)return `<tr><td colspan="${compact?5:9}" class="empty">No matching providers</td></tr>`;
  return rows.map(provider=>{
    const {count,stateClass,stateLabel}=provider,latency=provider.latency?`${provider.latency} ms`:'…';
    const healthChip = stateClass === 'bad' && provider.credential_configured === false
      ? `<button type="button" class="status ${stateClass} status-action" data-edit-provider="${escapeHtml(provider.id)}" title="Add the credential this provider requires" aria-label="Add credential for ${escapeHtml(provider.name)}"><span class="dot"></span>${stateLabel}</button>`
      : `<span class="status ${stateClass}"><span class="dot ${stateClass === 'ok' ? 'live' : ''}"></span>${stateLabel}</span>`;
    const statusChip = `<div class="provider-state">${providerToggle(provider, pendingProviders.has(provider.id)).outerHTML}${provider.enabled ? healthChip : ''}</div>`;
    if(compact)return `<tr><td><strong>${escapeHtml(provider.name)}</strong><br><span>${escapeHtml(provider.id)}</span></td><td>${statusChip}</td><td>${escapeHtml(provider.protocol)}</td><td>${count}</td><td>${latency}</td></tr>`;
    return `<tr><td><strong>${escapeHtml(provider.name)}</strong><br><span>${escapeHtml(provider.id)} · ${escapeHtml(provider.kind)}</span></td><td>${statusChip}</td><td>${escapeHtml(provider.protocol)}</td><td title="${escapeHtml(provider.base_url)}">${escapeHtml(provider.base_url)}</td><td>${escapeHtml(provider.auth_kind)}</td><td class="num">${count}</td><td class="num">${number(provider.requests)}</td><td class="num">${latency}</td><td class="row-actions"><button class="row-action" data-reset-provider="${escapeHtml(provider.id)}" title="Reset quota / clear circuit" aria-label="Reset quota for ${escapeHtml(provider.name)}">${iconSvg('rotate')}</button><button class="row-action" data-edit-provider="${escapeHtml(provider.id)}" title="Edit" aria-label="Edit ${escapeHtml(provider.name)}">${iconSvg('pencil')}</button><button class="row-action" data-delete-provider="${escapeHtml(provider.id)}" title="Delete" aria-label="Delete ${escapeHtml(provider.name)}">${iconSvg('trash')}</button></td></tr>`;
  }).join('');
}
function renderProviders(){
  const all=providerData();
  const dashboard=sortRows(all,'requests','desc').slice(0,10);
  byId('dashboardProviders').innerHTML=providerRows(true,dashboard);
  const filtered=filterRows(all,providerTableState.query,['name','id','kind','protocol','base_url','auth_kind','stateLabel']);
  const result=pageRows(sortRows(filtered,providerTableState.key,providerTableState.direction),providerTableState.page);
  providerTableState.page=result.page;byId('providerTable').innerHTML=providerRows(false,result.rows);
  byId('providerPager').innerHTML=pagerHtml('providers',result);
  const enabled=app.providers.filter(provider=>provider.enabled).length;byId('providerSummary').textContent=`${filtered.length}/${app.providers.length} · ${enabled} on`;
  document.querySelectorAll('[data-provider-sort]').forEach(control=>{const selected=control.dataset.providerSort===providerTableState.key;control.parentElement.setAttribute('aria-sort',selected?`${providerTableState.direction}ending`:'none');control.querySelector('span').textContent=selected?(providerTableState.direction==='asc'?'↑':'↓'):''});
}
function inventoryRows(){
  const routing=app.routing||{},deployments=routing.deployments||[],groups=routing.model_groups||[],aliases=Object.entries(routing.aliases||{}),fallbacks=Object.entries(routing.fallbacks||{});
  const deploymentRows=deployments.map(deployment=>{
    const mapping=deployment.model_group===deployment.upstream_model?deployment.model_group:`${deployment.model_group} → ${deployment.upstream_model}`;
    const cost=(deployment.input_cost_per_token||0)+(deployment.output_cost_per_token||0)?`${usd(deployment.input_cost_per_token)}/${usd(deployment.output_cost_per_token)} per token`:'free';
    return {kind:'Deployment',name:deployment.id,detail:`${mapping} · ${deployment.provider_id} · weight ${deployment.weight} · ${cost}`,state:deployment.enabled?'On':'Off'};
  });
  return [
    ...deploymentRows,
    ...groups.map(group=>({kind:'Group',name:group.name,detail:`${group.mode} · ${group.public?'public':'internal'}`,state:group.enabled?'On':'Off'})),
    ...aliases.map(([name,target])=>({kind:'Alias',name,detail:`→ ${target}`,state:'—'})),
    ...fallbacks.map(([name,targets])=>({kind:'Failover',name,detail:`→ ${targets.join(' → ')}`,state:'—'})),
    ...app.discovery.map(row=>({kind:'Discovery',name:row.model_id,detail:`${row.provider_id} · ${new Date((row.discovered_at||0)*1000).toLocaleString()}`,state:'Seen'})),
  ];
}
function renderRouting(){
  const all=inventoryRows(),scoped=inventoryTableState.kind==='all'?all:all.filter(row=>row.kind===inventoryTableState.kind);
  const filtered=filterRows(scoped,inventoryTableState.query,['kind','name','detail','state']);
  const result=pageRows(sortRows(filtered,inventoryTableState.key,inventoryTableState.direction),inventoryTableState.page);
  inventoryTableState.page=result.page;
  byId('inventoryTable').innerHTML=result.rows.map(row=>`<tr><td>${escapeHtml(row.kind)}</td><td class="primary-cell">${escapeHtml(row.name)}<small>${escapeHtml(row.detail)}</small></td><td>${escapeHtml(row.state)}</td></tr>`).join('')||'<tr><td class="empty" colspan="3">No matching inventory.</td></tr>';
  byId('inventoryPager').innerHTML=pagerHtml('inventory',result);byId('inventorySummary').textContent=`${filtered.length}/${all.length}`;
  document.querySelectorAll('[data-inventory-sort]').forEach(control=>{const selected=control.dataset.inventorySort===inventoryTableState.key;control.parentElement.setAttribute('aria-sort',selected?`${inventoryTableState.direction}ending`:'none');control.querySelector('span').textContent=selected?(inventoryTableState.direction==='asc'?'↑':'↓'):''});
}
function renderTraffic(target){
  const all=Object.entries(app.stats?.provider_requests||{}).sort((left,right)=>right[1]-left[1]);const total=all.reduce((sum,entry)=>sum+entry[1],0),entries=all.slice(0,10);
  const node=byId(target);if(!node)return;
  node.innerHTML=entries.length?entries.map(([provider,count])=>`<div class="bar-row"><div class="bar-meta"><strong>${escapeHtml(provider)}</strong><span>${number(count)} · ${total?Math.round(count/total*100):0}%</span></div><div class="bar"><span style="width:${total?count/total*100:0}%"></span></div></div>`).join(''):'<div class="empty">No traffic yet</div>';
}

function renderSelectors(){
  const providerSelect=byId('providerSelect');const selectedProvider=providerSelect.value;
  providerSelect.innerHTML='<option value="">Auto route</option>'+app.providers.filter(provider=>provider.enabled).map(provider=>`<option value="${escapeHtml(provider.id)}">${escapeHtml(provider.name)} · ${escapeHtml(provider.protocol)}</option>`).join('');
  if([...providerSelect.options].some(option=>option.value===selectedProvider))providerSelect.value=selectedProvider;
  syncFilterSelect(providerSelect, { mono: false, placeholder: 'Filter providers...', emptyText: 'No matching providers' });
  renderModelSelect();renderProviderConfig();
}
function getModelProviderGroup(option){
  if (Object.hasOwn(app.routing?.aliases || {}, option.id)) return 'Alias Groups';
  if(option.provider){
    const providerObj=app.providers.find(p=>p.id===option.provider);
    if(providerObj)return providerObj.name||providerObj.id;
    return option.provider;
  }
  if(option.id.includes('/')){
    const prefix=option.id.split('/')[0];
    const providerObj=app.providers.find(p=>p.id===prefix);
    if(providerObj)return providerObj.name||providerObj.id;
    return prefix;
  }
  const lowerId=option.id.toLowerCase();
  if(lowerId.includes('gpt')||lowerId.includes('openai'))return 'OpenAI';
  if(lowerId.includes('claude')||lowerId.includes('anthropic'))return 'Anthropic';
  if(lowerId.includes('gemini')||lowerId.includes('google'))return 'Google';
  if(lowerId.includes('grok')||lowerId.includes('xai'))return 'xAI';
  return 'Alias Groups';
}
function renderModelSelect(){
  const select=byId('modelSelect');const selected=select.value;const provider=app.providers.find(item=>item.id===byId('providerSelect').value);
  let options=modelOptions();
  if(!options.length)options=[{id:`${provider?.kind||'openai'}/default`,provider:provider?.id||''}];
  const groups={};
  options.forEach(option=>{
    const groupName=getModelProviderGroup(option);
    if(!groups[groupName])groups[groupName]=[];
    groups[groupName].push(option);
  });
  const groupNames=Object.keys(groups).sort((a,b)=>{
    if(a==='Alias Groups')return 1;
    if(b==='Alias Groups')return -1;
    return a.localeCompare(b);
  });
  select.innerHTML=groupNames.map(groupName=>{
    const optsHtml=groups[groupName].map(option=>`<option value="${escapeHtml(option.id)}">${escapeHtml(option.id)}${option.provider?` · ${escapeHtml(option.provider)}`:''}</option>`).join('');
    return `<optgroup label="${escapeHtml(groupName)}">${optsHtml}</optgroup>`;
  }).join('');
  if([...select.options].some(option=>option.value===selected))select.value=selected;
  syncFilterSelect(select, { mono: true, placeholder: 'Filter models...', emptyText: 'No matching models' });
  renderPreview();
}
function renderProviderConfig(){
  const provider=app.providers.find(item=>item.id===byId('providerSelect').value);const element=byId('providerConfig');
  if(!provider){element.innerHTML='<span class="chip">Automatic weighted failover</span><span class="chip">All healthy providers</span>';return}
  element.innerHTML=[provider.protocol,provider.timeout_ms === 0 ? 'Unlimited generation time' : `${provider.timeout_ms} ms timeout`,provider.auth_kind,provider.credential_configured?'credential ready':'credential pending'].map(value=>`<span class="chip">${escapeHtml(value)}</span>`).join('');
  element.prepend(providerToggle(provider, pendingProviders.has(provider.id)));
}

function requestedModel(){return byId('modelSelect').value||'openai/default'}
function generationConfig(){
  const config={temperature:Number(byId('temperatureNumber').value),top_p:Number(byId('topPNumber').value),stream:byId('stream').checked};
  const outputLimit=Number(byId('max_tokens').value);if(!Number.isSafeInteger(outputLimit)||outputLimit<0)throw new Error('Output tokens must be a nonnegative integer or empty.');if(outputLimit>0)config.max_tokens=outputLimit;
  const seed=byId('seed').value.trim(),stop=byId('stopSequence').value.trim();if(seed)config.seed=Number(seed);if(stop)config.stop=[stop];
  const frequency=Number(byId('frequencyPenalty').value),presence=Number(byId('presencePenalty').value);if(frequency)config.frequency_penalty=frequency;if(presence)config.presence_penalty=presence;
  if(byId('responseFormat').value==='json_object')config.response_format={type:'json_object'};return config;
}
function requestSpec(){
  const format=byId('apiFormat').value,model=requestedModel(),prompt=byId('prompt').value,system=byId('systemPrompt').value.trim(),config=generationConfig();
  if(format==='anthropic'){const body={model,max_tokens:config.max_tokens,messages:[{role:'user',content:prompt}],temperature:config.temperature,top_p:config.top_p,stream:config.stream};if(system)body.system=system;if(config.stop)body.stop_sequences=config.stop;return {path:'/v1/messages',body}}
  if(format==='responses'){const body={model,input:system?`${system}\n\n${prompt}`:prompt,temperature:config.temperature,top_p:config.top_p,max_output_tokens:config.max_tokens,stream:config.stream};if(config.response_format)body.text={format:{type:'json_object'}};return {path:'/v1/responses',body}}
  const messages=[];if(system)messages.push({role:'system',content:system});messages.push({role:'user',content:prompt});return {path:'/v1/chat/completions',body:{model,messages,...config}};
}
function renderPreview(){try{const spec=requestSpec();byId('requestPreview').textContent=`POST ${spec.path}\n\n${JSON.stringify(spec.body,null,2)}`;byId('responseModel').textContent=spec.body.model}catch(error){byId('requestPreview').textContent=error.message}}

async function runRequest(){
  if(!app.authenticated){toast('Sign in before running a request.');return}
  let spec;try{spec=requestSpec()}catch(error){byId('output').textContent=error.message;return}
  const button=byId('runButton'),started=performance.now();button.disabled=true;button.textContent='Running…';byId('output').textContent='Waiting for gateway response…';byId('responseStatus').textContent='Running';
  try{
    const response=await fetch(spec.path,{method:'POST',credentials:'same-origin',headers:{'content-type':'application/json'},body:JSON.stringify(spec.body)});const contentType=response.headers.get('content-type')||'';
    if(response.status===401){location.assign(`/login?next=${encodeURIComponent(location.pathname+location.search)}`);return}
    if(contentType.includes('text/event-stream')){const reader=response.body.getReader(),decoder=new TextDecoder();let text='';byId('output').textContent='';while(true){const chunk=await reader.read();if(chunk.done)break;text+=decoder.decode(chunk.value,{stream:true});byId('output').textContent=text}}
    else{const text=await response.text();let body;try{body=JSON.parse(text)}catch(_){body=text}if(!response.ok)throw new Error(body?.error?.message||String(body));byId('output').textContent=typeof body==='string'?body:JSON.stringify(body,null,2)}
    byId('responseStatus').textContent=`HTTP ${response.status}`;await refreshAll(false);
  }catch(error){byId('responseStatus').textContent='Error';byId('output').textContent=error.message;toast(error.message)}finally{byId('responseTime').textContent=`${Math.round(performance.now()-started)} ms`;button.disabled=false;button.textContent='Run request'}
}

async function runPace(){
  if(!app.authenticated){toast('Sign in before running PACE.');return}
  const button=byId('paceButton');button.disabled=true;button.textContent='Starting PACE…';
  try{const run=await api('/admin/benchmarks/runs',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({suite:'pace',model:requestedModel(),prompt:byId('prompt').value})});window.manticeNavigate(run.location||`/benchmarks/${run.id}`)}
  catch(error){byId('output').textContent=error.message;byId('responseStatus').textContent='PACE error';button.disabled=false;button.textContent='PACE ×1'}
}
async function discover(){
  if(!app.authenticated){toast('Sign in first.');return}
  const buttons=[byId('discoverButton'),byId('providersDiscoverButton')].filter(Boolean);
  const labels=new Map(buttons.map(button=>[button,button.textContent.trim()||'Discover']));
  buttons.forEach(button=>{button.disabled=true;button.dataset.busy='true';button.innerHTML=`${iconSvg('spinner')}${labels.get(button)}`});
  try{
    toast('Refreshing provider model discovery…');
    const result=await api('/admin/providers/discover',{method:'POST'});await refreshAll(false);
    const failures=(result.providers||[]).filter(provider=>provider.ok===false);
    if(failures.length){toast(`Discovery completed with ${failures.length} failure${failures.length===1?'':'s'}: ${failures.map(item=>`${item.id}: ${item.error||'unknown error'}`).join('; ')}`);return}
    toast('Model discovery complete.');
  }catch(error){toast(error.message)}finally{buttons.forEach(button=>{button.disabled=false;delete button.dataset.busy;button.innerHTML=`${iconSvg('refresh')}${labels.get(button)}`})}
}

function bindRange(rangeId,numberId,labelId){const range=byId(rangeId),numeric=byId(numberId),label=byId(labelId);range.addEventListener('input',()=>{numeric.value=range.value;label.textContent=Number(range.value).toFixed(rangeId==='top_p'?2:1);renderPreview()});numeric.addEventListener('input',()=>{range.value=numeric.value;label.textContent=Number(numeric.value||0).toFixed(rangeId==='top_p'?2:1);renderPreview()})}

let refreshTimer=null;
let visibilityHandler=null;
let statsRangeCleanup=null;
let playgroundCleanup=null;

function bindControls(){
  bindRange('temperature','temperatureNumber','temperatureLabel');bindRange('top_p','topPNumber','topPLabel');
  document.querySelectorAll('#playgroundPage input,#playgroundPage select,#playgroundPage textarea').forEach(element=>element.addEventListener('input',renderPreview));
  byId('providerSelect').addEventListener('change',()=>{renderModelSelect();renderProviderConfig()});byId('modelSelect').addEventListener('change',renderPreview);
  byId('refreshButton').addEventListener('click',()=>refreshAll(true));byId('runButton').addEventListener('click',runRequest);byId('paceButton').addEventListener('click',runPace);
  byId('discoverButton').addEventListener('click',discover);byId('providersDiscoverButton').addEventListener('click',discover);
  byId('buildUpdate')?.addEventListener('click',()=>location.reload());
  byId('addProviderButton')?.addEventListener('click',()=>composer?.openAdd());
  byId('providersPage').addEventListener('click',event=>{
    const sort=event.target.closest('[data-provider-sort]'),page=event.target.closest('[data-table="providers"]');
    if(sort){changeSort(providerTableState,sort.dataset.providerSort,['name','protocol']);renderProviders();return}
    if(page){providerTableState.page=Number(page.dataset.page);renderProviders();return}
    const inventorySort=event.target.closest('[data-inventory-sort]'),inventoryPage=event.target.closest('[data-table="inventory"]');
    if(inventorySort){changeSort(inventoryTableState,inventorySort.dataset.inventorySort,['kind','name','state']);renderRouting();return}
    if(inventoryPage){inventoryTableState.page=Number(inventoryPage.dataset.page);renderRouting();return}
    const editAttr=event.target.closest('[data-edit-provider]')?.dataset.editProvider;
    const delAttr=event.target.closest('[data-delete-provider]')?.dataset.deleteProvider;
    const resetAttr=event.target.closest('[data-reset-provider]')?.dataset.resetProvider;
    if(resetAttr){
      api(`/admin/providers/${encodeURIComponent(resetAttr)}/reset-quota`,{method:'POST'})
        .then(res=>{toast(res.message||'Reset complete.');refreshAll(false)})
        .catch(err=>toast(`Reset failed: ${err.message}`));
      return;
    }
    if(editAttr){const provider=app.providers.find(item=>item.id===editAttr);provider&&composer?.openEdit(provider,{focusCredential:event.target.closest('.status-action')!==null})}
    else if(delAttr){const provider=app.providers.find(item=>item.id===delAttr);provider&&composer?.deleteProvider(provider)}
  });
  byId('providerSearch').addEventListener('input',event=>{providerTableState.query=event.target.value;providerTableState.page=1;renderProviders()});
  byId('inventorySearch').addEventListener('input',event=>{inventoryTableState.query=event.target.value;inventoryTableState.page=1;renderRouting()});
  byId('inventoryKind').addEventListener('change',event=>{inventoryTableState.kind=event.target.value;inventoryTableState.page=1;renderRouting()});
  byId('clearResponse').addEventListener('click',()=>{byId('output').textContent='Ready.';byId('responseStatus').textContent='Ready';byId('responseTime').textContent='…'});
  byId('copyResponse').addEventListener('click',async()=>{await navigator.clipboard.writeText(byId('output').textContent);toast('Response copied.')});
}

export async function mount(root,ctx){
  Object.assign(window,{app,byId,api,escapeHtml,number,usd,providerState,toast});
  window.manticeApi=api;window.manticeRefresh=refreshAll;window.manticeToast=toast;
  providerControls = new AbortController();
  root.addEventListener('click', toggleProvider, { signal: providerControls.signal });
  bindControls();
  pluginsCleanup=mountPlugins({api, escapeHtml, toast, refresh:refreshAll});
  setView(ctx.view||'providers');
  renderPreview();
  if (ctx?.query?.get('add') === '1') {
    const openWhenReady = () => {
      if (composer) composer.openAdd();
      else setTimeout(openWhenReady, 60);
    };
    setTimeout(openWhenReady, 40);
  }
  import('/ui/console/stats-range.js').then(module=>{statsRangeCleanup=module.mountStatsRange?.()}).catch(error=>console.error('stats-range unavailable',error));
  import('/ui/playground/app.js').then(module=>{module.mountPlayground?.();playgroundCleanup=module.unmountPlayground}).catch(error=>console.error('playground unavailable',error));
  loadSession();
  visibilityHandler=()=>{if(!document.hidden&&app.connected)refreshAll(false)};
  document.addEventListener('visibilitychange',visibilityHandler);
  refreshTimer=setInterval(()=>{if(app.connected&&!document.hidden)refreshAll(false)},15000);
}

export function update(ctx){setView(ctx.view||'dashboard')}

export function unmount(){
  providerControls?.abort();
  pluginsCleanup?.();pluginsCleanup=null;
  composer?.cleanup();
  if(refreshTimer){clearInterval(refreshTimer);refreshTimer=null}
  if(visibilityHandler){document.removeEventListener('visibilitychange',visibilityHandler);visibilityHandler=null}
  statsRangeCleanup?.();statsRangeCleanup=null;
  playgroundCleanup?.();playgroundCleanup=null;
  adaptersUi?.cleanup();adaptersUi=null;
}
