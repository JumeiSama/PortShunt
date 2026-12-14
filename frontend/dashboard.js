'use strict';
// 所有快捷操作都转交原页面，沿用同一套授权、忙碌状态和失败恢复流程。
$('dashModes').onclick = e => { if(e.target.dataset.mode) $('modes').querySelector(`[data-mode="${e.target.dataset.mode}"]`).click(); };
$('dashProxy').onclick = () => ($('systemEnable').hidden ? $('systemDisable') : $('systemEnable')).click();
$('dashTun').onclick = () => $('switchTun').click();
$('openLive').addEventListener('click',()=>{
  const id = $('trafficScope').value === 'ports' || ($('trafficScope').value === 'all' && !hasSystem()) ? 'ports':'system';
  $('connectionScopes').querySelector(`[data-scope-id="${id}"]`).click();
});
function renderPorts(active) {
  $('listeningCount').textContent = `${active.filter(n=>n.listening).length} / ${active.length}`;
  $('dashboardCount').textContent = active.length;
  $('dashboardRows').innerHTML = active.slice(0,4).map(n=>`<div class="mini-port">
    <i class="status-dot ${n.listening?'':'offline'}" title="${n.listening?'已监听':'未监听'}"></i>
    <b title="${escapeHtml(n.name)}">${escapeHtml(n.name)}</b>
    <button class="copy-address" data-copy="${escapeHtml(addressFor(n))}" title="复制代理地址">${escapeHtml(addressFor(n))} ⧉</button>
    <span>${escapeHtml(delayLabel(n))}</span></div>`).join('');
  $('addPort').hidden = active.length >= 4;
  $('addPort').textContent = appState.nodes.length ? '＋ 选择节点' : '＋ 添加订阅';
  $('addPort').dataset.goto = appState.nodes.length ? 'nodes' : 'subscriptions';
}
function renderDashboard(menu,sub,status) {
  const ready = hasSystem(), tun = appState.tun || {}, route = currentRoute;
  const warning = status.message || tun.warning || status.pending;
  $('outState').textContent = warning ? '需检查' : ready ? (tun.enabled?'TUN 运行中':'已开启') : '已关闭';
  $('outState').classList.toggle('online',ready&&!warning);
  $('outState').title = warning || '';
  $('systemOverview').textContent = menu.mode === 'direct' ? '直接连接' : route.names.at(-1) || '未选择节点';
  $('systemOverview').title = route.text;
  $('routeDetail').textContent = [modeNames[menu.mode]+'模式',menu.mode === 'rule' ? '默认出口' : '',...route.names.slice(0,-1)].filter(Boolean).join(' · ');
  $('routeDetail').title = $('routeDetail').textContent;
  $('dashLocate').textContent = route.steps.length ? (ready?'定位节点':'定位已选') : '管理线路';
  $('dashDelay').disabled = !route.node || !!delayRun;
  $('dashDelay').textContent = delayText(route.node?.id,'测延迟');
  $('dashDelay').title = measured.get(route.node?.id)?.error || '使用系统代理页的测速网址';
  for(const button of $('dashModes').children) {
    button.setAttribute('aria-pressed',String(menu.mode===button.dataset.mode));
    button.disabled=systemBusy;
  }
  $('dashProxy').setAttribute('aria-checked',String(!!status.nodeId));
  $('dashProxy').disabled = systemBusy || ($('systemEnable').hidden ? $('systemDisable') : $('systemEnable')).disabled;
  $('dashTun').setAttribute('aria-checked',String(!!tun.enabled));
  $('dashTun').disabled = systemBusy || $('switchTun').disabled;
  const {total,upload,download,expire} = sub?.quota || {};
  const used = Number.isFinite(upload) && Number.isFinite(download) ? upload+download : null;
  const remaining = total>0 && used!==null ? Math.max(0,total-used) : null;
  const percent = remaining===null ? null : Math.round(100*remaining/total);
  const expired = expire && expire*1000 <= Date.now();
  $('quotaOverview').innerHTML = `<div class="ring" style="--progress:${percent||0}%"><b>${percent===null?'—':percent+'%'}</b></div>
    <div><b>${escapeHtml(sub?.name || (menu.source==='manual'?'手动导入':'暂无订阅'))}</b><p>${remaining===null?'未提供用量':`剩余 ${bytes(remaining)} / ${bytes(total)}`}</p><small>${expired?'已到期':'到期'} · ${formatDate(expire*1000)}</small></div>`;
  syncExitSelection(menu);
  syncTraffic();
}

let exitSignature, exitSerial = 0;
function syncExitSelection(menu) {
  const choices = hasSystem() ? [['system','系统 / TUN']] : [];
  for (const n of appState.nodes.filter(n=>n.listening)) choices.push([n.id,`${n.localPort} · ${n.name}`]);
  if(!hasSystem()) choices.push(['local','本机网络']);
  const select = $('exitScope');
  const prior = select.value;
  updateOptions(select, choices);
  // 入口消失时明确清掉上一个 IP，不会自动向新出口发出请求。
  if (prior === 'local' && choices[0][0] === 'system') select.selectedIndex = 0;
  const key = JSON.stringify([select.value,select.selectedOptions[0]?.text,select.value==='system' && [menu.source,menu.mode,menu.groups.map(g=>g.selected),currentRoute.leaf,appState.tun?.enabled,appState.systemProxy?.port]]);
  if (key === exitSignature) return;
  exitSignature = key; exitSerial++;
  $('inspectExit').disabled = false;
  $('inspectExit').textContent = '检测';
  $('exitResult').innerHTML = '<div class="ip-placeholder" aria-hidden="true">IP</div><div><b>尚未检测</b><p>查看出口 IP、网络归属和风险分</p></div>';
  $('exitNote').textContent = '点击后访问 IPQuery，对方可见该入口的出口 IP。';
}
$('exitScope').onchange = () => syncExitSelection(appState.catalog);
$('inspectExit').onclick = async () => {
  const id = $('exitScope').value, serial = ++exitSerial;
  const scope = ['local','system'].includes(id) ? id : 'ports';
  $('inspectExit').disabled = true;
  $('exitResult').textContent = '正在查询 IPQuery…';
  $('exitNote').textContent = '';
  try {
    const d = await postData('/diagnostics/exit',{scope,id});
    if (serial!==exitSerial) return;
    const region = [d.country,d.city].filter(Boolean).join(' · ');
    const info = [d.asn,d.org,d.hosting?'数据中心':d.mobile?'移动网络':''].filter(Boolean).join(' · ');
    const score = Number.isFinite(d.score) ? d.score : null;
    $('exitResult').innerHTML = `<div class="ring risk" style="--progress:${score||0}%"><b>${score??'—'}</b><small>风险分</small></div><div><b>${escapeHtml(d.ip)}</b><p>${escapeHtml(region||'地区未知')}</p><small title="${escapeHtml(info)}">${escapeHtml(info||'运营商未知')}</small></div>`;
    const time = new Date().toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
    $('exitNote').textContent = `${time} · IPQuery ${score===null?'未提供评分':'风险分 0–100，越高风险越大'}${id==='system'&&appState.catalog.mode==='rule'?' · 按规则访问':''}`;
  } catch(e) {
    if (serial!==exitSerial) return;
    $('exitResult').textContent = e.message;
    $('exitNote').textContent = '未获得结果，请检查所选入口。';
  } finally {
    if (serial===exitSerial) { $('inspectExit').disabled=false; $('inspectExit').textContent='重新检测'; }
  }
};

// 各内核的计数先在 Rust 中独立转成速率。这里仅叠加同一采样时刻的数据，不保存访问目标。
let historyPoints = [], chartKey = '', sampling = false, lastPaint = 0;
function syncTraffic() {
  const key = [$('trafficScope').value,hasSystem(),appState.running,appState.systemProxy?.port].join('/');
  if (key === chartKey) return;
  chartKey = key; showTraffic({});
}
function showTraffic(data) {
  const scope = $('trafficScope').value;
  const relevant = ['system','ports'].filter(k=>(scope==='all'||scope===k) && (k==='system'?hasSystem():appState.running));
  const samples = relevant.map(k=>data[k]).filter(d=>d?.available);
  const valid = samples.length>0;
  const sum = field => samples.reduce((total,d)=>total+(d[field]||0),0);
  if (!valid || performance.now()-lastPaint>3500) historyPoints=[];
  lastPaint = performance.now();
  if (valid) { historyPoints.push({up:sum('up'),down:sum('down')}); if(historyPoints.length>60)historyPoints.shift(); }
  for(const key of ['up','down']) {
    const peak = Math.max(0,...historyPoints.map(point=>point[key]));
    $(`${key}loadRate`).textContent = valid?`${bytes(sum(key))}/s`:'—';
    $(`${key}loadTotal`).textContent = valid?`累计 ${bytes(sum(key+'loadTotal'))}`:'累计 —';
    $(`${key}Peak`).textContent = valid?`峰值 ${bytes(peak)}/s`:'';
    const points = historyPoints.map((p,i)=>[300*(60-historyPoints.length+i)/59,57-50*p[key]/Math.max(1,peak)]);
    // 用相邻两次采样的中点连接二次曲线，让走势连续；数值和峰值始终使用原始采样。
    let path = points.length ? `M${points[0]}` : '';
    for(let i=1;i<points.length-1;i++) {
      const here=points[i], next=points[i+1];
      path+=` Q${here} ${(here[0]+next[0])/2},${(here[1]+next[1])/2}`;
    }
    if (points.length>1) path+=` L${points.at(-1)}`;
    $(`${key}Line`).setAttribute('d',path);
    $(`${key}Area`).setAttribute('d',path ? `${path} L300 62 H${points[0][0]} Z`:'');
  }
  $('activeCount').textContent = valid?sum('connections'):'—';
  $('coreMemory').textContent = valid && sum('memory') ? bytes(sum('memory')) : '—';
  $('trafficNote').textContent = !relevant.length?'入口未开启':!valid?'等待读数':samples.length!==relevant.length?'部分入口无数据':`最近 ${historyPoints.length} 次采样`;
}
async function refreshTraffic() {
  if (sampling || document.hidden || !$('view-dashboard').classList.contains('active') || !(appState.running || hasSystem())) return;
  const key = chartKey;
  sampling=true;
  try {const data=await api('/traffic'); if(key===chartKey)showTraffic(data);}
  catch {showTraffic({});} finally {sampling=false;}
}
$('trafficScope').onchange = () => { syncTraffic(); refreshTraffic(); };
