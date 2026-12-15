'use strict';
// 所有快捷操作都转交原页面，沿用同一套授权、忙碌状态和失败恢复流程。
$('dashModes').onclick = e => { if(e.target.dataset.mode) $('modes').querySelector(`[data-mode="${e.target.dataset.mode}"]`).click(); };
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
  $('routeDetail').textContent = [menu.mode==='rule'?'规则兜底':modeNames[menu.mode]+'模式',...route.names.slice(0,-1)].filter(Boolean).join(' · ');
  $('routeDetail').title = $('routeDetail').textContent;
  $('dashDelay').disabled = !route.node || !!delayRun;
  $('dashDelay').textContent = delayText(route.node?.id,'测延迟');
  $('dashDelay').title = measured.get(route.node?.id)?.error || '使用系统代理页的测速网址';
  for(const button of $('dashModes').children) {
    button.setAttribute('aria-pressed',String(menu.mode===button.dataset.mode));
    button.disabled=systemBusy;
  }
  $('dashRules').textContent = menu.mode==='rule' ? `${(menu.rules||0)+(appState.settings.rules?.length||0)} 条 ↗` : '未启用 ↗';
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

// 仅检测仪表盘选择的入口。自动检测与手动刷新共用一个请求，切换入口立即清空旧值。
// 只在内存中保留本轮结果。轮询刷新状态时不会每隔几秒向外部服务重复发送请求。
let exitSignature, exitRequest, exitTimer, nextExit = 0;
const autoExit = $('autoExit');
autoExit.checked = localStorage.getItem('portshunt-auto-exit') !== 'off';
autoExit.onchange = () => {
  localStorage.setItem('portshunt-auto-exit',autoExit.checked?'on':'off');
  exitSignature = undefined;
  syncExitSelection(appState.catalog);
};
function canInspect() {
  return !document.hidden && $('view-dashboard').classList.contains('active') && !systemBusy && !portsBusy;
}
function syncExitSelection(menu) {
  const choices = hasSystem() ? [['system',appState.systemProxy?.nodeId?'系统入口':'TUN 规则入口']] : [];
  for (const n of appState.nodes.filter(n=>n.listening)) choices.push([n.id,`${n.localPort} · ${n.name}`]);
  if(!hasSystem()) choices.push(['local','本机网络']);
  const select = $('exitScope'), prior = select.value;
  const hadPorts = [...select.options].some(o=>!['system','local'].includes(o.value));
  updateOptions(select, choices);
  if (prior === 'local' && (!hadPorts || hasSystem())) select.selectedIndex = 0;
  const id = select.value;
  const node = appState.nodes.find(n=>n.id===id);
  const source = id==='system' ? menu.source : node?.subscriptionId;
  const revision = appState.subscriptions.find(s=>s.id===source)?.updatedAt;
  const key = JSON.stringify([id,revision,select.selectedOptions[0]?.text,node?.server,node?.remotePort,
    id==='system' && [source,menu.mode,menu.groups.map(g=>[g.id,g.selected,liveGroups.groups?.[g.id]]),menu.catchall,
      currentRoute.leaf,appState.settings.rules,appState.tun?.enabled,appState.systemProxy?.port]]);
  if (key !== exitSignature) {
    exitSignature = key;
    clearTimeout(exitTimer); exitTimer = null;
    exitRequest?.abort(); exitRequest = null; nextExit = 0;
    $('inspectExit').disabled = false;
    $('exitResult').textContent = autoExit.checked?'等待线路就绪…':'自动检测已关闭';
    $('exitNote').textContent = '检测时 IPPure 和 IPQuery 可见所选入口的出口 IP。';
  }
  if (!autoExit.checked || !canInspect() || exitTimer || exitRequest || Date.now()<nextExit) return;
  // 连续切换节点时只测最终稳定的线路，避免自动组选路与首屏状态同步造成重复请求。
  exitTimer = setTimeout(()=>{ exitTimer=null; if (canInspect()) inspectExit(); },650);
}
function showExit(reports,errors=[]) {
  // 按实际出口聚合，不能拿另一条线路的归属或评分来填空。同 IP 时只展示一次地址，
  // 两个来源仍然各自署名。数字 0 是有效结果，缺少分数的来源仍可提供地区、ASN 等信息。
  const addresses = new Map();
  for (const r of reports) {
    if (!addresses.has(r.ip)) addresses.set(r.ip,[]);
    addresses.get(r.ip).push(r);
  }
  const blocks = [];
  for (const [ip,records] of addresses) {
    const field = key => records.find(r=>r[key])?.[key];
    const type = records.some(r=>r.residential===true)?'住宅网络':field('hosting')?'数据中心':field('mobile')?'移动网络':records.some(r=>r.residential===false)?'非住宅网络':'';
    const info = [...new Set([field('country'),field('city'),type,field('asn'),field('org')].filter(Boolean))].join(' · ');
    const scores = records.map(r=>{
      const label = r.scoreProvider ? `${r.scoreProvider} 补查` : r.provider;
      const text = Number.isFinite(r.score) ? `${r.score} / 100` : r.lookupError || '未提供评分';
      return `<span class="risk-row">${escapeHtml(label)} <b>${escapeHtml(text)}</b></span>`;
    });
    const source = records.some(r=>r.scoreProvider||r.lookupError) ? `${records[0].provider} · ` : '';
    blocks.push(`<div class="exit-address"><div class="exit-line"><span class="ip-family">${ip.includes(':')?'IPv6':'IPv4'}</span><code>${escapeHtml(ip)}</code>${scores.join('')}</div>
      <small>${escapeHtml(source+(info||'暂无网络归属信息'))}</small></div>`);
  }
  $('exitResult').innerHTML = `<div class="exit-details">${blocks.join('')}</div>`;
  const time = new Date().toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
  const note = addresses.size>1 ? (new Set(reports.map(r=>r.ip.includes(':'))).size>1?'双栈出口分别计分':'不同出口分别计分') : '';
  $('exitNote').textContent = [time,'风险分越低越好',note,...errors].filter(Boolean).join(' · ');
}
async function inspectExit() {
  if (exitRequest || !canInspect()) return;
  clearTimeout(exitTimer); exitTimer=null;
  const id = $('exitScope').value, run = exitRequest = new AbortController();
  const scope = ['local','system'].includes(id) ? id : 'ports';
  $('inspectExit').disabled = true;
  $('exitResult').textContent = '正在检测出口…';
  $('exitNote').textContent = 'IPPure 和 IPQuery 将分别检测当前出口。';
  try {
    const data = await api('/diagnostics/exit',{method:'POST',body:{scope,id},signal:run.signal});
    if (run !== exitRequest) return;
    showExit(data.reports,data.errors);
    const partial = data.errors?.length || data.reports.some(r=>r.lookupError);
    nextExit = Date.now()+(partial?60000:300000);
  } catch(e) {
    if (run !== exitRequest) return;
    $('exitResult').textContent = e.message;
    $('exitNote').textContent = autoExit.checked?'一分钟后自动重试':'请检查所选入口。';
    nextExit = Date.now()+60000;
  } finally {
    if (run === exitRequest) { exitRequest=null; $('inspectExit').disabled=false; }
  }
}
$('exitScope').onchange = () => syncExitSelection(appState.catalog);
$('inspectExit').onclick = inspectExit;

// 保留最近一分钟的内存采样。切换入口时重置，避免不同数据源出现在同一条曲线上。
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
