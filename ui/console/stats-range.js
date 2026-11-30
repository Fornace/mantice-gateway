import { mountStatsActivity } from '../statistics/activity-table.js';

const allowedRanges=['15m','1h','6h','24h','7d','all'];
const rangeNames={'15m':'Last 15 minutes','1h':'Last hour','6h':'Last 6 hours','24h':'Last 24 hours','7d':'Last 7 days','all':'All history'};
const escapeHtml=value=>String(value).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;');
const number=value=>Number(value||0).toLocaleString(undefined,{maximumFractionDigits:1});
const usd=value=>new Intl.NumberFormat(undefined,{style:'currency',currency:'USD',maximumFractionDigits:6}).format(value||0);
const byId=id=>document.getElementById(id);
const api=path=>fetch(path,{credentials:'same-origin'}).then(r=>r.ok?r.json():Promise.reject(new Error(`${r.status} ${r.statusText||'request failed'}`)));
const app=()=>window.app||{};
const providerState=p=>window.providerState?window.providerState(p):['',''];
const toast=m=>{const n=byId('toast');if(!n)return;n.textContent=m;n.classList.add('show');clearTimeout(toast.t);toast.t=setTimeout(()=>n.classList.remove('show'),2600)};

export function mountStatsRange(){
  const requestedRange=new URLSearchParams(location.search).get('range');
  let selectedRange=allowedRanges.includes(requestedRange)?requestedRange:'15m';
  let loading=false,pendingToast=false,active=true,modelCleanup=null,waitTimer=null,pollTimer=null;
  const activity=mountStatsActivity({byId,escapeHtml,number,app,providerState,getRange:function(){return selectedRange}});
  window.manticeSelectedStatsRange=()=>selectedRange;

  function syncRangeControls(){
    document.querySelectorAll('[data-stats-range]').forEach(function(button){
      const activeFlag=button.dataset.statsRange===selectedRange;
      button.setAttribute('aria-pressed',activeFlag?'true':'false');
    });
  }
  function updateRangeUrl(){
    if(location.pathname!=='/statistics')return;
    const url=new URL(location.href);url.searchParams.set('range',selectedRange);history.replaceState(null,'',url.pathname+url.search);
  }
  function renderRoutingActivity(data){
    const total=data.recorded_requests||0,successes=data.successes||0,failures=data.failures||0;
    const tokens=(data.input_tokens||0)+(data.output_tokens||0);
    const set=(id,val)=>{const n=byId(id);if(n)n.textContent=val};
    set('rangeRequests',number(total));
    set('rangeRequestsNote',number(successes)+' successful · '+number(failures)+' failed');
    set('rangeSuccessRate',total?((successes/total)*100).toFixed(1)+'%':'—');
    set('rangeSuccessNote','Recorded terminal outcomes');
    set('rangeLatency',total?number(data.average_latency_ms||0)+' ms':'—');
    set('rangeLatencyNote',usd(data.cost_usd||0)+' recorded cost');
    set('rangeTokens',number(tokens));
    set('rangeTokensNote',number(data.input_tokens||0)+' input · '+number(data.output_tokens||0)+' output');
    const range=data.range||{},from=range.from,to=(range.to_exclusive||0)-1;
    const clock=new Intl.DateTimeFormat(undefined,{timeZone:'UTC',month:'short',day:'numeric',hour:'2-digit',minute:'2-digit',hour12:false});
    set('statsRangeMeta',(from==null?'All recorded history':clock.format(new Date(from*1000))+' – '+clock.format(new Date(to*1000))+' UTC')+' · refreshed now');
    activity.render(data);
  }
  async function refreshRoutingActivity(showToast){
    if(!active||!app().authenticated||!app().connected)return;
    if(loading){pendingToast=pendingToast||showToast;return}
    const requested=selectedRange;
    loading=true;const sr=byId('statsRange');if(sr)sr.setAttribute('aria-busy','true');
    try{
      const result=await Promise.all([api('/admin/stats/range?range='+encodeURIComponent(requested)),api('/admin/route-circuits')]),data=result[0];
      if(!active||requested!==selectedRange)return;
      renderRoutingActivity(data);activity.renderQuarantines(result[1]);
      if(showToast)toast(rangeNames[requested]+' loaded.');
    }catch(error){
      const meta=byId('statsRangeMeta');if(meta)meta.textContent='Routing activity unavailable · '+error.message;
      if(showToast)toast(error.message);
    }finally{
      loading=false;const node=byId('statsRange');if(node)node.removeAttribute('aria-busy');
      if(requested!==selectedRange){const toastPending=pendingToast;pendingToast=false;refreshRoutingActivity(toastPending)}
    }
  }
  function chooseRange(range,showToast){
    if(!allowedRanges.includes(range))return;
    selectedRange=range;syncRangeControls();updateRangeUrl();document.dispatchEvent(new CustomEvent('mantice:stats-range',{detail:{range:range}}));refreshRoutingActivity(showToast);
  }
  document.querySelectorAll('[data-stats-range]').forEach(function(button){
    button.addEventListener('click',function(){chooseRange(button.dataset.statsRange,true)});
  });
  const onViewChanged=function(event){if(event.detail&&event.detail.view==='statistics')setTimeout(updateRangeUrl,0)};
  document.addEventListener('mantice:view-changed',onViewChanged);
  syncRangeControls();
  document.querySelectorAll('[data-stats-tab]').forEach(function(button){
    button.addEventListener('click',function(){
      const tab=button.dataset.statsTab;
      document.querySelectorAll('[data-stats-tab]').forEach(function(item){item.setAttribute('aria-selected',item===button?'true':'false')});
      document.querySelectorAll('[data-stats-panel]').forEach(function(panel){panel.hidden=panel.dataset.statsPanel!==tab});
    });
  });
  import('/ui/statistics/model-stats.js').then(function(module){if(!active)return;modelCleanup=module.mountModelStats({getRange:function(){return selectedRange}})}).catch(function(error){console.error('model stats unavailable',error)});
  (function waitForConfiguration(){
    if(!active)return;
    if(app().authenticated&&app().connected){updateRangeUrl();refreshRoutingActivity(false);return}
    waitTimer=setTimeout(waitForConfiguration,250);
  })();
  pollTimer=setInterval(function(){if(active&&app().authenticated&&app().connected&&!document.hidden)refreshRoutingActivity(false)},15000);

  return function cleanup(){
    active=false;
    if(waitTimer)clearTimeout(waitTimer);
    if(pollTimer)clearInterval(pollTimer);
    document.removeEventListener('mantice:view-changed',onViewChanged);
    if(modelCleanup)modelCleanup();
    activity.cleanup();
  };
}
