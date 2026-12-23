'use strict';
// WebKit 每秒替换速率和用量时会重新计算祖先容器查询，在中间布局时把滚动
// 位置截到较短的页面。只在真实宽度跨过排版断点时换列，不写 scrollTop，
// 因此触控板惯性、主动上滚以及用量排行自己的滚动位置都不受轮询干扰。
// 写样式推迟到下一帧，避免 WebKit 在同一轮测量中收到自身高度变化。
const dashboardSize = new ResizeObserver(entries=>requestAnimationFrame(()=>{
  const rem=parseFloat(getComputedStyle(document.documentElement).fontSize);
  for(const {target,contentRect:{width}} of entries) {
    if(!width) continue;
    if(target.id==='view-dashboard') {
      for(const breakpoint of [40,42,52])
        target.classList.toggle('within-'+breakpoint,width<=breakpoint*rem);
    } else target.classList.toggle('compact-tile',width<=320);
  }
}));
for (const tile of document.querySelectorAll('#view-dashboard,.usage-tile,.service-tile,.quality'))
  dashboardSize.observe(tile);

// 所有快捷操作都转交原页面，沿用同一套授权、忙碌状态和失败恢复流程。
$('dashModes').onclick = e => { if(e.target.dataset.mode) $('modes').querySelector(`[data-mode="${e.target.dataset.mode}"]`).click(); };
$('openLive').addEventListener('click',()=>{
  const scope = $('trafficScope').value;
  const id = scope==='ports' || (scope!=='system' && !hasSystem()) ? 'ports':'system';
  $('connectionScopes').querySelector(`[data-scope-id="${id}"]`).click();
});
// 单独同步测速入口，确保结果和可点击状态同时写回，其他卡片不必先刷新成功。
function syncDashboardDelay() {
  const route=currentRoute;
  $('dashDelay').disabled = !route.node || !!delayRun;
  const {key}=routeTarget();
  $('dashDelay').textContent = delayText(key,'测延迟');
  $('dashDelay').dataset.tone=delayTone(measured.get(key));
  $('dashDelay').title = delayHint(measured.get(key), '使用系统代理页的测速网址');
}
// 国旗单独绘制，避免某些系统缺少区域表情时将它渲染成方框。
// 匹配地区码时要求完整分词，不能让 network 一类普通单词误触发。
const flagCode=code=>code==='TW'?'CN':code;
function dashboardTitle(title,isNode) {
  const taiwan=isNode && /🇹🇼|台[湾灣]|臺[湾灣]|台北|臺北|高雄|(?:^|[^a-z])(?:tw(?:n)?|taiwan|taipei)(?=$|[^a-z])/i.test(title);
  const flag=$('overviewFlag');
  flag.hidden=!taiwan;
  flag.dataset.code=taiwan?flagCode('TW'):'';
  $('systemOverview').textContent=taiwan?(title.replace(/🇹🇼|🇨🇳/gu,'').trim() || '台湾'):title;
}
function renderDashboard(menu,sub,status) {
  const ready = hasSystem(), tun = appState.tun || {}, route = currentRoute;
  const warning = status.message || tun.warning || (ready && appState.coreHealth?.warning) || status.pending;
  $('outState').textContent = warning ? '需检查' : ready ? (tun.enabled?'TUN 运行中':status.nodeId?'已开启':'局域网代理') : '已关闭';
  $('outState').classList.toggle('online',ready&&!warning);
  $('outState').title = warning || '';
  // 节点名称来自订阅，即使与“连接失败”等界面词完全重名也不可翻译。
  $('systemOverview').translate = !route.node;
  dashboardTitle(menu.mode==='direct'?'直接连接':route.names.at(-1)||'未选择节点',!!route.node && menu.mode!=='direct');
  $('systemOverview').title = route.text;
  syncDashboardDelay();
  for(const button of $('dashModes').children) {
    button.setAttribute('aria-pressed',String(menu.mode===button.dataset.mode));
    button.disabled=systemBusy;
  }
  $('dashRules').textContent = menu.mode==='rule' ? `${(menu.rules||0)+(appState.settings.rules?.length||0)} 条 ↗` : '未启用 ↗';
  syncTun();
  const {total,upload,download,expire} = sub?.quota || {};
  const used = Number.isFinite(upload) && Number.isFinite(download) ? upload+download : null;
  const remaining = total>0 && used!==null ? Math.max(0,total-used) : null;
  const percent = remaining===null ? null : Math.round(100*remaining/total);
  const expired = expire && expire*1000 <= Date.now();
  $('quotaOverview').innerHTML = `<div class="ring" style="--progress:${percent||0}%"><b>${percent===null?'—':percent+'%'}</b></div>
    <div><b${sub?.name?' translate="no"':''}>${escapeHtml(sub?.name || (menu.source==='manual'?'手动导入':'暂无订阅'))}</b><p>${remaining===null?'未提供用量':`剩余 ${bytes(remaining)} / ${bytes(total)}`}</p><small>${expired?'已到期':'到期'} · ${formatDate(expire*1000)}</small></div>`;
  syncExitSelection(menu);
  syncTraffic();
}

// 仅检测仪表盘选择的入口。自动检测与手动刷新共用一个请求，切换入口立即清空旧值。
// 只在内存中保留本轮结果。轮询刷新状态时不会每隔几秒向外部服务重复发送请求。
let exitSignature, confirmedLeaf, exitRequest, exitTimer, serviceRequest, nextExit = 0, nextServices = 0;
// 同一线路直接保留已渲染的结果和时间戳。避免把 IP 或检测记录写入持久化存储，
// 切页、切换语言、卡片重排都不会丢失上一次结果，换线时再一起清除。
function cancelChecks() {
  clearTimeout(exitTimer); exitTimer=null;
  exitRequest?.abort(); exitRequest=null;
  serviceRequest?.abort(); serviceRequest=null;
  for (const id of ['refreshServices','inspectExit']) {
    $(id).removeAttribute('aria-busy');
    $(id).disabled=false;
  }
}
let offlinePreferred = localStorage.getItem('portshunt-offline-exit') === 'on';
const autoExit = $('autoExit');
autoExit.checked = localStorage.getItem('portshunt-auto-exit') !== 'off';
autoExit.onchange = () => {
  localStorage.setItem('portshunt-auto-exit',autoExit.checked?'on':'off');
  // 关闭自动检测立即取消在途联网，保留已完成的结果，也不打断本地名单查询。
  if (!autoExit.checked && !offlinePreferred) cancelChecks();
  syncExitSelection(appState.catalog);
};
function canInspect() {
  return !document.hidden && document.querySelector('.deck > :is(.quality,.service-tile):not([hidden])') && $('view-dashboard').classList.contains('active') && !systemBusy && !portsBusy;
}
function syncExitSelection(menu) {
  // 自动入口在系统代理/TUN 与本机之间切换。明确选定的固定端口关闭后保留占位，
  // 不为它借用其他出口。离线模式和关闭自动检查仍有最高优先级。
  const choices = hasSystem() ? [['system',appState.systemProxy?.nodeId?'系统入口':appState.tun?.enabled?'TUN 规则入口':'局域网代理']] : [['local','本机网络']];
  for (const n of appState.nodes.filter(n=>n.listening)) choices.push([n.id,`${n.localPort} · ${n.name}`]);
  const select = $('exitScope'), prior = select.value;
  const closed = prior && !offlinePreferred && !['system','local','offline'].includes(prior) && !choices.some(([key])=>key===prior);
  if (closed) choices.unshift([prior,'入口已关闭']);
  choices.push(['offline','离线查询']);
  updateOptions(select, choices);
  // 记住离线模式，重启后也不主动发送回显请求。输入的地址只保存在当前输入框。
  if (offlinePreferred) select.value = 'offline';
  else if (prior==='local' || prior==='system') select.selectedIndex = 0;
  const id = select.value;
  const node = appState.nodes.find(n=>n.id===id);
  const source = id==='system' ? menu.source : node?.subscriptionId;
  const revision = appState.subscriptions.find(s=>s.id===source)?.updatedAt;
  const offline = id==='offline';
  $('offlineCheck').hidden = !offline;
  $('inspectExit').hidden = offline;
  const scopeLabel = choices.find(([key])=>key===id)?.[1] || '';
  // 入口身份只取稳定的配置和当前路径。规则可能指定其他手选组，要保留这些选择；
  // 无关测速组的轮询变化、显示文案、暂时拿不到内核结果都不代表当前线路改变。
  const key = offline ? 'offline' : JSON.stringify([id,!!closed,source,revision,
    node && [node.server,node.remotePort,node.localPort,appState.advanced?.ports?.[id]?.selected,appState.portRules],
    id!=='local' && appState.advanced?.revision,
    id==='system' && [menu.mode,menu.catchall,menu.groups.filter(g=>['select','smart'].includes(g.kind)).map(g=>[g.id,g.selected]),
      appState.settings.rules,appState.tun?.enabled,appState.tun?.uplink,appState.systemProxy?.port]]);
  const leaf = id==='system' ? currentRoute.leaf : undefined;
  const changed = key!==exitSignature || (leaf!=null && confirmedLeaf!=null && leaf!==confirmedLeaf);
  if (changed) {
    exitSignature=key;
    confirmedLeaf=leaf;
    cancelChecks();
    nextExit=nextServices=0;
    $('exitResult').textContent=$('serviceResults').textContent='';
    $('exitResult').title='';
    $('exitNote').hidden=!offline;
    $('exitNote').title='';
    $('exitNote').textContent=offline?'支持 drop_v4.json 或 drop_v6.json':'';
    $('serviceNote').hidden=true;
    $('serviceNote').title='';
    if (offline || closed) {
      $('exitResult').textContent=offline?'仅在本地查询':'请选择可用入口';
      $('serviceResults').textContent=offline?'离线模式':'入口已关闭';
    }
  } else if (leaf!=null) confirmedLeaf=leaf;
  $('serviceScope').translate = !node;
  // 使用选项的已翻译文本，防止多语言轮询每五秒重新写一次订阅名。
  const label = select.selectedOptions[0]?.text || scopeLabel;
  if ($('serviceScope').textContent!==label) $('serviceScope').textContent=$('serviceScope').title=label;
  $('inspectExit').disabled=!!closed || !!exitRequest;
  $('refreshServices').disabled=!!closed || offline || !!serviceRequest;
  if (offline || closed) return;
  const pending = autoExit.checked?'等待线路就绪…':'自动检测已关闭';
  if (!exitRequest && !nextExit && $('exitResult').textContent!==pending) $('exitResult').textContent=pending;
  if (!serviceRequest && !nextServices && $('serviceResults').textContent!==pending) $('serviceResults').textContent=pending;
  if (!autoExit.checked || !canInspect() || exitTimer) return;

  // 两张卡片有独立的刷新周期。只调度到期且可见的卡片，延迟后再次确认，
  // 避免快速切页、重新显示卡片或用户已手动刷新时多发请求。
  const dueExit=()=>!document.querySelector('.quality').hidden && !exitRequest && Date.now()>=nextExit;
  const dueServices=()=>!document.querySelector('.service-tile').hidden && !serviceRequest && Date.now()>=nextServices;
  if (!dueExit() && !dueServices()) return;
  exitTimer = setTimeout(()=>{
    exitTimer=null;
    if (!canInspect() || !autoExit.checked) return;
    if (dueExit()) void inspectExit(false);
    if (dueServices()) void inspectServices();
  },650);
}
function selectedEntry() {
  const scope=$('exitScope').value;
  return ['local','system','offline'].includes(scope) ? {scope} : {scope:'ports',id:scope};
}
function checkedAt() {
  return new Date().toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
}
// 八个标识用同一画布、线宽、端点与主题色重绘。仅内联本地静态路径，
// 不向第三方图标服务器发请求，也不将接口返回的名字作为路径或 SVG 代码。
const serviceSymbols=new Map([
  ['Netflix','<path d="M5 21V3h3.5L19 21l-3.5-.6L5 3m3.5 6v11.4L5 21m14 0V3h-3.5v12"/>'],
  ['Disney+','<path d="M3 7Q10 0 18 6M3 10C13 6 23 20 9 20 0 20 1 14 11 15M7 11v10M19 8v6m-3-3h6"/>'],
  ['YouTube','<rect x="2" y="5" width="20" height="14" rx="4.5"/><path d="m10 9 5 3-5 3z"/>'],
  ['TikTok','<path d="M13 3h3q.6 4.5 5 5v3.4a9 9 0 0 1-5-1.7v5.7a6.4 6.4 0 1 1-7.4-6.3v3.4a3 3 0 1 0 4.4 2.9Z"/>'],
  ['ChatGPT',Array.from({length:6},(_,i)=>`<path d="M9 13.7V7.4a4.9 4.9 0 0 1 9.3-2.2l.3.7" transform="rotate(${i*60} 12 12)"/>`).join('')],
  ['Claude',Array.from({length:6},(_,i)=>`<path d="M12 12 11 2.5M12 12l3.8-7.7" transform="rotate(${i*60} 12 12)"/>`).join('')],
  ['Gemini','<path d="M12 2c1.3 5.8 4.2 8.7 10 10-5.8 1.3-8.7 4.2-10 10C10.7 16.2 7.8 13.3 2 12 7.8 10.7 10.7 7.8 12 2Z"/>'],
  ['GitHub','<path d="M9 21v-3c-3.9 1.2-4.1-1.7-6-2.2M15 21v-2.8c0-1.2-.2-2-1-2.5 3.4-.4 6-1.6 6-6a5 5 0 0 0-1.5-3.6c.4-1.2.4-2.4.1-3.6-1.4 0-3 .9-4.1 1.6a13 13 0 0 0-5 0C8.4 3.4 6.8 2.5 5.4 2.5c-.3 1.2-.3 2.4.1 3.6A5 5 0 0 0 4 9.7c0 4.4 2.6 5.6 6 6-.8.5-1 1.3-1 2.5"/>']
]);
function serviceSymbol(name) {
  const paths=serviceSymbols.get(name);
  return paths?`<svg class="service-symbol" viewBox="0 0 24 24" aria-hidden="true">${paths}</svg>`:'';
}
// 地区只来自该服务。能连接时直接显示地区或可达，保留明确的网络错误和限制。
function serviceLabel(tone,status,country) {
  if(tone==='reachable')return country || '可达';
  if(tone==='limited')return '受限';
  return {'超时':'超时','连接失败':'失败','已限流':'限流','服务异常':'异常','页面不存在':'未找到'}[status] || '待确认';
}
function refreshFailed(result,note,error) {
  if (!result.firstElementChild) {
    result.textContent=error.message;
    return;
  }
  note.hidden=false;
  note.textContent='刷新失败，保留上次结果';
  note.title=error.message;
}
async function inspectServices() {
  if (document.querySelector('.service-tile').hidden || !canInspect() || serviceRequest || $('refreshServices').disabled || $('exitScope').value==='offline') return;
  const run = serviceRequest = new AbortController();
  $('refreshServices').disabled=true;
  $('refreshServices').setAttribute('aria-busy','true');
  if (!$('serviceResults').firstElementChild) $('serviceResults').textContent='正在检测服务…';
  try {
    const {services}=await api('/diagnostics/services',{method:'POST',body:selectedEntry(),signal:run.signal});
    if (run!==serviceRequest) return;
    $('serviceResults').innerHTML=services.map(({name,status,state,detail,region,observed})=>{
      // 使用后端的证据等级，不再由中文文案推断成功；白名单防止未知值进入样式。
      const tone=['reachable','limited'].includes(state)?state:'uncertain';
      // 分流时不同服务看到的 IP 可能不同，缺少地区证据时不能填入通用出口。
      const country=[region,observed?.region].find(v=>/^[A-Z]{2}$/.test(v||'')) || '';
      const label=serviceLabel(tone,status,country);
      const actual=observed?.ip?[monitorText('服务回显'),observed.ip,observed.region].filter(Boolean).join(' · '):'';
      const evidence=[status,detail||'暂无检测依据。',actual].filter(Boolean).join('\n');
      return `<div class="service-line ${tone}" role="group" tabindex="0" title="${escapeHtml(evidence)}" aria-label="${escapeHtml(name+' · '+label+'\n'+evidence)}">${serviceSymbol(name)}<b>${escapeHtml(name)}</b><span>${escapeHtml(label)}</span></div>`;
    }).join('');
    $('serviceNote').hidden=true;
    nextServices=Date.now()+1800000;
  } catch(e) {
    if (run!==serviceRequest) return;
    refreshFailed($('serviceResults'),$('serviceNote'),e);
    nextServices=Date.now()+300000;
  } finally {
    if (run===serviceRequest) {serviceRequest=null; $('refreshServices').disabled=false; $('refreshServices').removeAttribute('aria-busy');}
  }
}
$('refreshServices').onclick=inspectServices;
// 国旗使用包内 SVG。只有地区变化才翻转，定时刷新不重复播放。换线时清空旧 IP。
let previousCountry='';
function regionName(code) {
  try {return new Intl.DisplayNames([document.documentElement.lang],{type:'region'}).of(code)||code;}
  catch {return code;}
}
document.addEventListener('portshunt:language',()=>{
  const label=$('exitResult').querySelector('.exit-region');
  if(label)label.textContent=regionName(label.dataset.code);
});
function showOnlineExit(reports,rating) {
  const primary=reports.find(r=>r.ip===rating?.ip) || reports.find(r=>r.country) || reports[0];
  if(!primary)throw Error('当前入口没有收到有效的公网地址回显，可切换至离线查询');
  const maximum=Number.isInteger(rating?.maximum) && rating.maximum>0 ? rating.maximum : 90;
  const rated=Number.isInteger(rating?.value) && rating.value>=0 && rating.value<=maximum && rating.ip===primary.ip;
  const tone=!rated?'unknown':rating.value>=80?'good':rating.value>=50?'medium':'poor';
  const info=reports.map(r=>`IPv${r.family}  ${r.ip}  ${r.org||''}`).join('\n');
  const signals=rated?(rating.signals||[]).join(' · ') || '未发现风险标记':'风险数据不足';
  const code=typeof primary.country==='string' ? primary.country.toUpperCase() : '';
  const country=/^[A-Z]{2}$/.test(code) ? code : '';
  const turn=country && country!==previousCountry;
  previousCountry=country;
  // 与节点标题、代理组共用旗帜映射。地区名称和服务检测仍按回显的地区码展示。
  const flag=country?`<span class="exit-flag${turn?' turn':''}" data-code="${flagCode(country)}" aria-hidden="true"></span>`:'';
  const region=country?`<span class="exit-region" translate="no" data-code="${country}">${escapeHtml(regionName(country))}</span>`:'';
  // 18 格对应默认上限 90 的 18 个五分区间，按真实上限取比例。
  // 缺失或与当前 IP 不匹配的评分显示空刻度，不能把它当成 0 分。
  const filled=rated?Math.round(18*rating.value/maximum):0;
  const ticks=Array.from({length:18},(_,i)=>`<i${i<filled?' class="lit"':''}></i>`).join('');
  $('exitResult').innerHTML=`<div class="quality-summary ${tone}">
    <div class="quality-copy"><div class="quality-title">${flag}${region}<b>${escapeHtml(signals)}</b></div>
      <div class="quality-address"><code>${escapeHtml(primary.ip)}</code>
        <button type="button" class="icon-action" data-copy="${escapeHtml(primary.ip)}" title="复制出口 IP" aria-label="复制出口 IP">
          <svg viewBox="0 0 24 24" aria-hidden="true"><rect x="8" y="8" width="12" height="14" rx="3"/><path d="M15 5V4a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2"/></svg>
        </button></div>
      <small>${escapeHtml([primary.asn?`AS${primary.asn}`:'',primary.org].filter(Boolean).join(' · '))}</small></div>
    <div class="quality-mark"><strong>${rated?rating.value:'—'}</strong><small>/${maximum}</small>
      <div class="quality-ticks" aria-hidden="true">${ticks}</div></div></div>`;
  const detail=rated?[(rating.sources||[]).join(' · '),'本地估算，分数越高表示已知风险越少'].join('\n'):'缺少同一 IP 的网络属性或风险记录';
  $('exitResult').title=[checkedAt(),info,detail].join('\n');
}
function showExit(reports,offline=false,rating=null) {
  $('exitNote').hidden=!offline;
  if(!offline)return showOnlineExit(reports,rating);
  // 离线文件只提供一条名单线索，不用它推算综合分数。
  const rows = reports.map(r=>{
    const status = r.listed===true ? '在高风险名单中' : r.listed===false ? '不在此名单中' : r.published ? '网段库已过期' : '网段库不可用';
    const stamp = r.published ? new Date(r.published*1000).toISOString().slice(0,10) : '';
    const details = [r.asn ? `AS${r.asn}` : '',r.org,r.network].filter(Boolean).join(' · ');
    const info = [stamp && `名单日期 ${stamp} UTC`,r.network].filter(Boolean).join(' · ');
    return `<div class="exit-address"><div class="exit-line"><span class="ip-family">IPv${escapeHtml(r.family)}</span><code>${escapeHtml(r.ip)}</code>
      <span class="range-result ${r.listed===true?'matched':r.listed===false?'checked':''}" title="${escapeHtml(info)}">${status}</span></div>
      ${details?`<small>${escapeHtml(details)}</small>`:''}</div>`;
  });
  $('exitResult').innerHTML = `<div class="exit-details">${rows.join('')}</div>`;
  $('exitNote').textContent = reports.some(r=>r.listed==null) ? '请选择有效的本地名单' : '离线 · 仅表示名单匹配结果';
  $('exitNote').title = 'The Spamhaus Project · 仅匹配名单所列网段，无法判断完整的历史信誉。';
}
async function inspectExit(manual=true) {
  if (exitRequest || !canInspect()) return;
  clearTimeout(exitTimer); exitTimer=null;
  const choice=$('exitScope').value, offline=choice==='offline';
  const body = selectedEntry();
  // 手动点击 IP 刷新按按钮说明同时检测服务。自动刷新由各自的到期时间控制。
  if (!offline && manual) void inspectServices();
  const run = exitRequest = new AbortController();
  $('inspectExit').disabled = true;
  $('inspectExit').setAttribute('aria-busy','true');
  if (offline || !$('exitResult').firstElementChild) {
    $('exitResult').title='';
    $('exitResult').textContent = offline ? '正在查询本地网段库…' : '正在检测出口…';
    $('exitNote').textContent = offline ? '仅在本机处理' : '';
  }
  try {
    if (offline) {
      body.address = $('offlineAddress').value.trim();
      const file = $('offlineFile').files[0];
      if (file) {
        if (file.size > 2*1024*1024) throw Error('名单文件不能超过 2 MB');
        body.list = await file.text();
        if (run !== exitRequest) return;
      }
    }
    const data = await api('/diagnostics/exit',{method:'POST',body,signal:run.signal});
    if (run !== exitRequest) return;
    showExit(data.reports,offline,data.rating);
    nextExit = Date.now()+300000;
  } catch(e) {
    if (run !== exitRequest) return;
    refreshFailed($('exitResult'),$('exitNote'),e);
    if (offline) $('exitNote').textContent='地址不会发送给外部服务';
    nextExit = Date.now()+60000;
  } finally {
    if (run === exitRequest) { exitRequest=null; $('inspectExit').disabled=false; $('inspectExit').removeAttribute('aria-busy'); }
  }
}
$('exitScope').onchange = () => {
  offlinePreferred=$('exitScope').value==='offline';
  localStorage.setItem('portshunt-offline-exit',offlinePreferred?'on':'off');
  syncExitSelection(appState.catalog);
};
$('offlineCheck').onsubmit = e => {e.preventDefault(); inspectExit();};
function resetOffline() {
  // 输入或文件改变时，过期响应不能再覆盖新地址。
  exitRequest?.abort(); exitRequest=null;
  $('inspectExit').removeAttribute('aria-busy');
  $('exitResult').textContent='等待查询';
  $('exitNote').textContent='仅在本机处理';
  $('exitNote').title='';
}
$('offlineAddress').oninput = resetOffline;
$('chooseList').onclick = () => $('offlineFile').click();
$('clearList').onclick = () => { $('offlineFile').value=''; $('offlineFile').onchange(); };
$('offlineFile').onchange = () => {
  const file = $('offlineFile').files[0];
  $('listName').textContent = file?.name || '使用缓存';
  $('clearList').hidden = !file;
  resetOffline();
};
$('inspectExit').onclick = () => inspectExit();

// 网卡包含直连流量，无法按应用拆分。排行只使用内核提供的字节数，不用网卡补差。
let usageData={}, lastRanking='';
function showUsage() {
  const selector=$('trafficScope'), onDevice=selector.value==='device';
  const scope=onDevice?'all':selector.value, totals=new Map();
  const device=usageData.device, line=$('deviceTraffic');
  const deviceTotal=device?.available?bytes(device.uploadTotal+device.downloadTotal):'—';
  $('usageSource').textContent=selector.selectedOptions[0].textContent;
  let total=0, known=0;
  for (const key of ['system','ports']) {
    if (scope!=='all' && scope!==key) continue;
    const group=usageData[key];
    total+=group?.total||0;
    for (const [label,size] of Object.entries(group?.apps||{})) {
      totals.set(label,(totals.get(label)||0)+size);
      known+=size;
    }
  }
  const entries=[...totals];
  if (total>known) entries.push(['未识别',total-known]);
  entries.sort((a,b)=>b[1]-a[1] || a[0].localeCompare(b[0]));
  $('usageTotal').textContent=onDevice?deviceTotal:bytes(total);
  $('usageNote').textContent=onDevice?'本次运行 · 上传与下载，含直连':`本次运行 · ${totals.size} 个应用 · 上传与下载`;
  line.hidden=!onDevice && !device?.available;
  line.textContent=onDevice?'以上排行仅统计代理流量 · '+bytes(total):'Mac 网卡合计（含直连） · '+deviceTotal;
  const ranking=entries.map(([label,size],i)=>`<div class="usage-row"><span>${i+1}</span><b${totals.has(label)?' translate="no"':''} title="${escapeHtml(label)}">${escapeHtml(label)}</b><div class="usage-track"><i style="width:${100*size/total}%"></i></div><span>${bytes(size)}</span></div>`).join('') || '<small>暂无代理流量</small>';
  if (lastRanking!==ranking) {
    lastRanking=ranking;
    const list=$('usageRanking'), position=list.scrollTop;
    list.innerHTML=ranking;
    list.scrollTop=position;
  }
}

// 保留最近一分钟的内存采样。切换入口时重置，避免不同数据源出现在同一条曲线上。
let historyPoints = [], chartKey = '', sampling = false, lastPaint = 0;
function syncTraffic() {
  const scope = $('trafficScope').value;
  // 网卡的计量范围不随代理启停变化，不能因此清空曲线。
  const key = scope==='device'?scope:[scope,hasSystem(),appState.running,appState.systemProxy?.port].join('/');
  if (key === chartKey) return;
  historyPoints=[];
  chartKey = key; showTraffic({});
}
// 两条线共享时间和纵轴。使用单调时钟，系统校时不会让曲线倒退。
// 键盘选择绑定采样对象，轮询时读数不会每秒跳到另一条记录。
const chart = $('trendChart');
let selectedSample = null;
function inspectTrend(sample) {
  selectedSample = sample;
  const current = sample || historyPoints.at(-1);
  $('trendCursor').hidden = !sample;
  const lastIndex = Math.max(0,historyPoints.length-1);
  chart.setAttribute('aria-valuemax', lastIndex);
  chart.setAttribute('aria-valuenow', sample ? historyPoints.indexOf(sample) : lastIndex);
  if (!current) {
    chart.setAttribute('aria-valuetext','等待读数');
    return;
  }
  const age = (historyPoints.at(-1).time-current.time)/1000;
  const label = (age ? Math.round(age)+' 秒前' : '现在')+' · 下载 '+bytes(current.down)+'/s · 上传 '+bytes(current.up)+'/s';
  chart.setAttribute('aria-valuetext',label);
  if (!sample) return;
  $('trendCursor').style.left = (1-age/60)*100+'%';
  $('trendValue').textContent = label;
  const cursorX = $('trendCursor').offsetLeft;
  const available = chart.clientWidth - cursorX - $('trendValue').offsetWidth;
  $('trendValue').style.transform = 'translateX('+Math.min(0, Math.max(-cursorX, available))+'px)';
}
chart.addEventListener('pointermove', event => {
  if (!historyPoints.length) return;
  const rect = chart.getBoundingClientRect();
  const time = historyPoints.at(-1).time - 60000*(1-(event.clientX-rect.left)/rect.width);
  if (time < historyPoints[0].time - 650) return inspectTrend(null);
  inspectTrend(historyPoints.reduce((a,b)=>Math.abs(a.time-time)<Math.abs(b.time-time)?a:b));
});
for (const type of ['pointerleave','blur']) chart.addEventListener(type,()=>inspectTrend(null));
chart.addEventListener('keydown',event => {
  if (!historyPoints.length) return;
  const last=historyPoints.length-1, index=selectedSample ? historyPoints.indexOf(selectedSample) : last;
  const target={ArrowLeft:index-1, ArrowRight:index+1, Home:0, End:last}[event.key];
  if (target===undefined && event.key!=='Escape') return;
  event.preventDefault();
  inspectTrend(target===undefined?null:historyPoints[Math.max(0,Math.min(last,target))]);
});
function drawTrend() {
  const latest=historyPoints.at(-1);
  const peak=Math.max(4,...historyPoints.map(p=>Math.max(p.up,p.down)));
  const unit=Math.min(4,Math.floor(Math.log2(peak)/10));
  // 刻度取整到 1、2、2.5、5 的十进制倍数，低流量也能看清变化。
  const interval=peak/1024**unit/4, base=10**Math.floor(Math.log10(interval));
  const step=[1,2,2.5,5,10].find(v=>v*base>=interval)*base;
  const ceiling=step*4*1024**unit;
  $('trendScale').innerHTML=latest ? [4,3,2,1,0].map(n=>'<span>'+Number((step*n).toPrecision(3))+'</span>').join('') : '';
  $('trendScale').dataset.unit=['B','KB','MB','GB','TB'][unit]+'/s';
  $('trendEmpty').hidden=!!latest;
  for (const key of ['down','up']) {
    const points=historyPoints.map(p=>[600-(latest.time-p.time)/100,160*(1-p[key]/ceiling)]);
    let path=latest?'M'+points[0]:'';
    // 每段控制点限制在相邻读数之间，经过真实采样点且不会画出虚假的峰值。
    for (let i=1;i<points.length;i++) {
      const [x,y]=points[i], [px,py]=points[i-1], third=(x-px)/3;
      path+=' C'+(px+third)+' '+py+' '+(x-third)+' '+y+' '+x+' '+y;
    }
    $(key+'Line').setAttribute('d',path);
    $(key+'Area').setAttribute('d',latest?path+' V160 H'+points[0][0]+' Z':'');
    $(key+'End').hidden=!latest;
    if (latest) $(key+'End').style.bottom=latest[key]/ceiling*100+'%';
  }
  inspectTrend(historyPoints.includes(selectedSample)?selectedSample:null);
}
function showTraffic(data, sampleTime=performance.now()) {
  if (data.usage) usageData=data.usage;
  const select=$('trafficScope');
  // 首次读到网卡才提供此选项。之后即使读数中断，也不要偷偷换成另一组数据。
  if (data.usage?.device?.available && !select.querySelector('[value="device"]')) {
    // 网卡是可选的独立口径，异步收到首次读数时保留系统代理默认值及用户的手动选择。
    select.add(new Option('Mac 网卡','device'));
  }
  showUsage();
  const scope = select.value, onDevice=scope==='device';
  const relevant = ['system','ports'].filter(k=>(onDevice||scope==='all'||scope===k) && (k==='system'?hasSystem():appState.running));
  const engines = relevant.map(k=>data[k]).filter(d=>d?.available);
  const samples = onDevice ? [data.usage?.device].filter(d=>d?.available) : engines;
  const valid = samples.length>0;
  const sum = field => samples.reduce((total,d)=>total+(d[field]||0),0);
  if (!valid || sampleTime-lastPaint>3500 || sampleTime<lastPaint) historyPoints=[];
  lastPaint = sampleTime;
  if (valid) {
    historyPoints.push({time:sampleTime, up:sum('up'), down:sum('down')});
    while (historyPoints.length>60 || sampleTime-historyPoints[0].time>60000) historyPoints.shift();
  }
  for(const key of ['up','down']) {
    const peak = Math.max(0,...historyPoints.map(point=>point[key]));
    const rate=$(key+'loadRate');
    rate.textContent='—';
    if (valid) {
      const [value,unit]=bytes(sum(key)).split(' ');
      const suffix=document.createElement('small');
      suffix.textContent=' '+unit+'/s';
      rate.replaceChildren(value,suffix);
    }
    // 累计口径与排行一致，节点切换后新内核从零开始，历史用量仍属于这次运行。
    const groups=['ports','system'].filter(k=>scope==='all'||scope===k).map(k=>usageData[k]);
    const accumulated=groups.reduce((n,g)=>n+(g?.[key+'load']||0),0);
    const counter=onDevice?usageData.device?.[key+'loadTotal']:groups.some(g=>g)?accumulated:valid?sum(key+'loadTotal'):null;
    $(`${key}loadTotal`).textContent = Number.isFinite(counter)?`累计 ${bytes(counter)}`:'累计 —';
    $(`${key}loadRate`).title='最近 5 秒平均速率';
    $(`${key}Peak`).textContent = valid?`峰值 ${bytes(peak)}/s`:'';
  }
  drawTrend();
  // 物理网卡不提供代理连接与内存数。实时状态只反映正在运行的代理内核。
  // 缺一份读数时不把另一份冒充完整合计，内核停机后立即清空。
  const memory=engines.length===relevant.length && engines.every(d=>Number.isFinite(d.memory)&&d.memory>0)
    ? engines.reduce((n,d)=>n+d.memory,0) : 0;
  $('activeCount').textContent = engines.length?engines.reduce((n,d)=>n+d.connections,0):'—';
  $('coreMemory').textContent = memory ? bytes(memory) : '—';
  $('trafficNote').textContent = !relevant.length?'代理入口未开启':!engines.length?'等待内核读数':engines.length!==relevant.length?'部分入口无数据':`代理入口 · ${engines.length} 个内核运行中`;
}
async function refreshTraffic() {
  if (sampling || document.hidden || !$('view-dashboard').classList.contains('active')) return;
  // 关闭服务后仍取最后一次会话累计，避免在别的页面停止代理后看不到排行。
  if (appState.platform!=='macos' && !(appState.running || hasSystem()) && idleUsageKey===chartKey) return;
  const key = chartKey;
  sampling=true;
  try {const data=await api('/traffic'); if(key===chartKey){showTraffic(data);idleUsageKey=appState.running||hasSystem()?null:key;}}
  catch {showTraffic({});} finally {sampling=false;}
}
let idleUsageKey=null;
$('trafficScope').onchange = () => {
  $('usageRanking').scrollTop=0;
  syncTraffic(); refreshTraffic();
};
