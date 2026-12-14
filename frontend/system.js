"use strict";
// 订阅配额和本机采样的瞬时速度属于不同数据源。缺少上报时保留未知值。
function formatDate(value, withTime=false) {
  if (!value) return "未提供";
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "未提供";
  const two = n => String(n).padStart(2,"0");
  return `${date.getFullYear()}-${two(date.getMonth()+1)}-${two(date.getDate())}` + (withTime ? ` ${two(date.getHours())}:${two(date.getMinutes())}` : "");
}
function quotaCard(sub) {
  const {total,upload,download,expire} = sub.quota || {};
  const known = Number.isFinite(upload) && Number.isFinite(download);
  const used = known ? upload + download : null;
  const remaining = known && total > 0 ? Math.max(total-used,0) : null;
  const rate = remaining == null ? null : Math.min(100, used*100/total);
  const expired = expire && Date.now()>=expire*1000;
  return `<div class="quota ${expired||remaining===0?'exhausted':''}">
    <div><span>剩余 <strong>${remaining==null?'未提供':bytes(remaining)}</strong></span><span>已用 ${known?bytes(used):'未提供'} / 总量 ${total?bytes(total):'未提供'}</span></div>
    ${rate===null?'':`<div class="track" role="progressbar" aria-label="已用流量" aria-valuenow="${Math.round(rate)}"><i style="width:${rate}%"></i></div>`}
    <div><span>${expired?'已到期':'到期日期'} · ${formatDate(expire*1000)}</span><span>${rate===null?'':`已用 ${Math.round(rate)}%`}</span></div>
  </div>`;
}
function sourceOptions() {
  const ids=new Set(appState.nodes.map(n=>n.subscriptionId || 'manual'));
  const list=appState.subscriptions.filter(s=>ids.has(s.id)).map(s=>[s.id,s.name]);
  if (ids.has('manual')) list.push(['manual','手动导入']);
  return list;
}
function updateOptions(select, choices) {
  // 五秒轮询时保留打开的下拉框，只有真实来源变化才替换 DOM。
  const signature=JSON.stringify(choices);
  if (select.dataset.signature===signature) return;
  const value=select.value;
  select.replaceChildren(...choices.map(([id,name])=>new Option(name,id)));
  if (choices.some(([id])=>id===value)) select.value=value;
  select.dataset.signature=signature;
}
const kindNames={select:'手动选择','url-test':'自动测速',fallback:'故障转移','load-balance':'负载均衡'};
const modeNames={rule:'规则',global:'全局',direct:'直连'};
let systemBusy=false, renderedGroups='', previousSource='';
const expanded=new Set();
function renderSystemProxy() {
  const {systemProxy:status={},catalog:menu={groups:[],source:'',mode:'rule'}}=appState;
  const active=!!status.nodeId;
  const direct=menu.mode==='direct';
  const sub=appState.subscriptions.find(s=>s.id===menu.source);
  if(!hasSystem() || direct || liveGroups.source!==menu.source) liveGroups={};
  const select=$('systemSource');
  const choices=sourceOptions();
  updateOptions(select,choices.length?choices:[['','暂无订阅或节点']]);
  select.value=menu.source;
  select.disabled=systemBusy || !choices.length || status.pending;
  $('systemState').textContent=status.pending?'待恢复':active?(status.message?'需检查':'已开启'):'已关闭';
  $('systemState').classList.toggle('connected',active && !status.message);
  $('systemDot').hidden=!active&&!appState.tun?.enabled;
  $('systemNetwork').textContent=[status.network,active?`127.0.0.1:${status.port}`:'独立系统入口'].filter(Boolean).join('  ·  ');
  $('systemEnable').hidden=status.pending || active;
  $('systemEnable').disabled=systemBusy || (!menu.groups.length && !direct) || !!status.message;
  $('systemDisable').hidden=!status.pending && !active;
  $('systemDisable').disabled=systemBusy;
  $('systemDisable').textContent=status.pending?'恢复原设置':'关闭系统代理';
  for(const button of $('modes').children) {
    button.setAttribute('aria-pressed',String(button.dataset.mode===menu.mode));
    button.disabled=systemBusy;
  }
  const hints={rule:`先匹配自定义规则，再匹配 ${menu.rules || 0} 条订阅规则。未匹配时走默认出口。`,global:'所有系统代理请求使用默认出口，忽略分流规则。',direct:'系统代理请求直接连接，不经过代理组。'};
  const warning=menu.skipped && menu.mode==='rule'?` 有 ${menu.skipped} 项规则或分组未导入，请核对订阅。`:'';
  $('systemHint').textContent=systemBusy?'正在应用系统代理设置…':status.message || hints[menu.mode]+warning;
  $('systemHint').classList.toggle('warning',Boolean(status.message || warning));
  resetMeasurements();
  const labels=new Map([['DIRECT','直连'],['REJECT','拒绝'],['REJECT-DROP','丢弃']]);
  const nodes=new Map(appState.nodes.map(n=>[n.id,n]));
  for (const n of nodes.values()) labels.set(n.id,n.name);
  const groups=new Map(menu.groups.map(g=>[g.id,g]));
  for(const group of menu.groups)labels.set(group.id,group.name);
  const describe=id=>labels.get(id)||'未选择';
  const runtime=(active||appState.tun?.enabled)&&liveGroups.source===menu.source?liveGroups:{};
  const sorted=$('sortDelay').checked;
  const route = group => resolveRoute(group,groups,runtime,describe);
  currentRoute = route(direct ? undefined : menu.groups[0]);
  currentRoute.node = nodes.get(currentRoute.leaf);
  renderDashboard(menu,sub,status);
  $('locateCurrent').disabled = !currentRoute.steps.length;
  $('locateCurrent').textContent = hasSystem() ? '定位当前节点' : '定位已选节点';
  $('groupTest').disabled = !delayRun && (direct || !menu.groups.length);
  $('delayUrl').disabled = $('resetDelay').disabled = !!delayRun;
  if(menu.source!==previousSource){expanded.clear();previousSource=menu.source;$('groupSearch').value='';}
  $('groupCount').textContent=menu.groups.length;
  const query=$('groupSearch').value.trim().toLowerCase();
  $('groupTest').textContent = delayRun ? '取消测速' : query ? '测试匹配节点' : '全部测速';
  const key=JSON.stringify([runtime.groups,sorted,menu,[...labels],query,[...expanded],systemBusy,resultVersion]);
  if(key===renderedGroups)return;
  renderedGroups=key;
  // 只绘制展开组，几百个节点被多个分组引用时仍然可以轻量浏览。
  const list=$('groupList');
  if(direct || !menu.groups.length){
    list.innerHTML=direct?'<div class="panel empty-state">直连模式已保留原有选择。切回规则或全局模式即可使用代理组。</div>':'<div class="panel empty-state">请先在订阅管理中导入订阅。旧订阅请刷新一次，以获取代理组和用量。</div>';
    return;
  }
  list.innerHTML=menu.groups.map(group=>{
    const matches=group.name.toLowerCase().includes(query);
    const members=group.members.filter(id=>matches||describe(id).toLowerCase().includes(query));
    if (!members.length) return '';
    const open=!!query||expanded.has(group.id), manual=group.kind==='select';
    const id=escapeHtml(group.id);
    if(sorted)members.sort((a,b)=>(measured.get(a)?.delay||Infinity)-(measured.get(b)?.delay||Infinity));
    const items=open?members.map(item=>{
      const selected=(manual?group.selected:runtime.groups?.[group.id])===item;
      const type=nodes.get(item)?.protocol.toUpperCase() || (groups.has(item)?'代理组':'内置策略');
      const sample = measured.get(item), name = escapeHtml(describe(item));
      // 选择和测速是两个同级按钮，自动组只锁定选择，测速不会触发切换。
      return `<div class="member-tile"><button class="member" aria-pressed="${selected}" data-group="${id}" data-member="${escapeHtml(item)}" ${!manual||systemBusy?'disabled':''}><b>${name}</b><small>${escapeHtml(type)}</small>${selected?'<i>✓</i>':''}</button>
        ${nodes.has(item)?`<button class="probe ${sample?.error?'failed':''}" data-probe="${escapeHtml(item)}" title="${escapeHtml(sample?.error || '单独测试该节点')}" aria-label="测试 ${name} 延迟" ${delayRun?'disabled':''}>${delayText(item)}</button>`:''}</div>`;
    }).join(''):'';
    return `<article class="panel group"><div class="group-top"><button class="group-summary" data-expand="${id}" aria-expanded="${open}"><span><b>${escapeHtml(group.name)}</b><small><em>${kindNames[group.kind]}</em>${escapeHtml(route(group).text)}</small></span><span class="member-count">${group.members.length}</span><svg viewBox="0 0 20 20"><path d="m5 8 5 5 5-5"/></svg></button><button class="link-button group-probe" data-test-group="${id}" ${delayRun?'disabled':''}>组测速</button></div>${open?`<div class="members">${items}</div>`:''}</article>`;
  }).join('') || '<div class="panel empty-state">没有匹配的代理组或节点</div>';
}
async function changeSystem(body) {
  if(systemBusy)return;
  systemBusy=true; liveGroups={}; pollSerial++; renderSystemProxy();syncTun();
  try {await api('/system-proxy',{method:'POST',body});}
  catch(error){notify(error.message);}
  finally {systemBusy=false;await refresh();renderSystemProxy();pollGroups();}
}
$('systemEnable').onclick=()=>changeSystem({action:'enable'});
$('systemDisable').onclick=()=>changeSystem({action:'disable'});
$('systemSource').onchange=e=>changeSystem({action:'source',source:e.target.value});
$('modes').onclick=e=>{if(e.target.dataset.mode)changeSystem({action:'mode',mode:e.target.dataset.mode})};
$('groupSearch').oninput=renderSystemProxy;
$('groupList').onclick=e=>{
  const button=e.target.closest('button');if(!button)return;
  const {expand,group,member,probe,testGroup}=button.dataset;
  if (probe) return measure([probe]);
  if (testGroup) {
    const ids = collectMembers(testGroup);
    if (!ids.length) return notify('此组没有可测节点');
    $('groupSearch').value=''; expanded.add(testGroup);
    return measure(ids);
  }
  if (expand) {
    expanded.has(expand)?expanded.delete(expand):expanded.add(expand);
    if ($('groupSearch').value) $('groupSearch').value='';
    renderSystemProxy();
  } else if(member)changeSystem({action:'select',source:appState.catalog.source,group,member});
};

// Windows 标题栏点击与原生窗口行为共用关闭事件，保留“关闭到托盘”偏好。
let windowsReady=false;
function syncPlatform(){
  if(appState.platform!=='windows'||windowsReady)return;
  windowsReady=true;
  $('platformLabel').textContent='Windows · x64';
  $('titlebar').hidden=false;
  document.body.classList.add('windows');
  const control=async action=>{
    try {
      const response=await fetch(`/window?${action}`,{method:'POST',headers:{'X-PortShunt-UI':'1'}});
      if(!response.ok)throw Error('未能更新窗口状态');
      const {maximized,fullscreen}=await response.json();
      for(const [key,label,value] of [['maximize',maximized?'还原':'最大化',maximized],['fullscreen',fullscreen?'退出全屏':'全屏',fullscreen]]) {
        const button=document.querySelector(`[data-window="${key}"]`);
        button.title=label;button.setAttribute('aria-label',label);button.setAttribute('aria-pressed',String(value));
      }
    }catch(error){if(action!=='close')notify(error.message);}
  };
  document.querySelectorAll('[data-window]').forEach(button=>button.onclick=()=>control(button.dataset.window));
  $('dragZone').ondblclick=()=>control('maximize');
  // 单击不触发原生拖拽，保留双击最大化。仅在鼠标按住并移动后开始拖拽。
  $('dragZone').onpointerdown=e=>{if(e.button===0)$('dragZone').onpointermove=move=>{
    if(move.buttons===1 && Math.hypot(move.clientX-e.clientX,move.clientY-e.clientY)>3){$('dragZone').onpointermove=null;control('drag');}
  }};
  $('dragZone').onpointerup=()=>{$('dragZone').onpointermove=null};
  document.addEventListener('keydown',e=>{
    if(e.key==='F11' || (e.key==='Escape' && document.querySelector('[data-window=fullscreen]').getAttribute('aria-pressed')==='true' && !$('renameDialog').open)){e.preventDefault();control('fullscreen');}
  });
  let timer;
  window.addEventListener('resize',()=>{clearTimeout(timer);timer=setTimeout(()=>control('status'),120)});
  control('status');
}
