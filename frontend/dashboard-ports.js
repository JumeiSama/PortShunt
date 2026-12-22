'use strict';
// LAN 地址来自本机网卡。只有正在监听并允许共享的固定端口才能拼上这个 IP。
// 系统入口始终绑定回环，不把局域网网卡和系统代理的临时端口拼成不可用的地址。
let dashboardPorts=[], dashHost='', lanSaving=false, portMarkup;
const dashNetwork=$('dashNetwork'), dashList=$('dashboardRows'), dashSearch=$('dashSearch');
const dashPort=$('dashPort');
let lanError='';
function syncDashboardLan(entries, error) {
  const old=dashHost;
  updateOptions(dashNetwork,entries.map(({interface:label,ip})=>[ip,label]));
  dashNetwork.hidden=entries.length<2;
  dashHost=dashNetwork.value;
  lanError=error;
  if(old!==dashHost) renderPorts(dashboardPorts);
  else syncLanAddress();
}
dashNetwork.onchange=()=>{
  dashHost=dashNetwork.value;
  renderPorts(dashboardPorts);
};
dashPort.onchange=syncLanAddress;

// 地址栏和下方每一行使用同一条件。已分配、仅本机或等待重启的端口都不能冒充可用入口。
function canSharePort(node) {
  return node.localPort>0 && node.lanAllowed!==false;
}
function sharedPort(node) {
  return appState.settings.allowLan && appState.running && !appState.pendingRestart &&
    node.listening && canSharePort(node);
}
function syncLanAddress() {
  // 保留用户选择的端口号。筛选、收藏排序、自动轮询或网卡变化不应偷换出口。
  // 开启前也能查看和预选已分配的端口，但只有监听成功后才拼出可连接的地址。
  const enabled=appState.settings.allowLan;
  const choices=dashboardPorts.filter(enabled?sharedPort:canSharePort);
  updateOptions(dashPort,choices.map(n=>[String(n.localPort),n.localPort+' · '+(appState.portInfo?.[n.localPort]?.note||n.name)]));
  dashPort.hidden=!dashHost || !choices.length || (enabled && choices.length===1);
  const node=enabled && choices.find(n=>String(n.localPort)===dashPort.value);
  dashPort.title=dashPort.selectedOptions[0]?.text || '';
  const copy=$('dashIp'), hint=$('dashLanHint');
  // 未共享时保留单独复制网卡 IP 的能力；显示端口时复制的必定是完整 IP:端口。
  const address=dashHost && node ? addressFor(node,dashHost) : dashHost;
  copy.textContent=address || '无局域网 IP';
  copy.disabled=!address || lanSaving;
  if(address && !lanSaving)copy.dataset.copy=address;
  else delete copy.dataset.copy;
  copy.title=lanError || (!dashHost?'未找到私有 IPv4，请检查 Wi-Fi 或有线网络。':node?'复制代理地址':'复制局域网 IP');
  hint.hidden=!dashHost || !!node || !appState.settings.allowLan;
  if(!hint.hidden) hint.textContent=!dashboardPorts.length?'请先分配固定端口':
    !dashboardPorts.some(canSharePort)?'端口均仅限本机':
    appState.pendingRestart?'请重启多端口代理，使端口设置生效。':
    !appState.running?'请启动多端口代理':'暂无可共享的监听端口';
}
function syncDashboardSwitches(){
  const busy=portsBusy || !!restarting || lanSaving;
  $('dashLan').setAttribute('aria-checked',String(!!appState.settings.allowLan));
  $('dashLan').disabled=busy || savingPreferences || $('testButton').disabled;
  $('dashTest').disabled=busy || $('testButton').disabled || !!appState.pendingRestart;
  $('dashTest').textContent=$('testButton').disabled?'测速中…':'测速';
  $('dashStart').disabled=busy;
}
$('dashLan').onclick=async ()=>{
  if(lanSaving || portsBusy || restarting || savingPreferences || $('testButton').disabled)return;
  const enabled=!appState.settings.allowLan;
  const eligible=dashboardPorts.some(canSharePort);
  const start=enabled && eligible && !appState.running;
  // 先锁住入口再等待异步确认，避免连续点击重复提交。只有用户明确同意一起启动，
  // 才让原本停止的多端口服务开始监听。取消或端口冲突时按实际配置恢复开关。
  lanSaving=true;
  let submitted=false;
  syncDashboardSwitches();
  try {
    if(enabled) {
      const detail=!eligible?'请只在可信网络中开启。当前没有可共享的固定端口，请先分配端口并允许局域网访问。':
        start?'仅在可信网络中开启。这会启动多端口代理，同一网络的设备可访问允许共享的固定端口。':
        '仅在可信网络中开启。局域网设备将能访问允许共享的固定端口，运行中的端口会重连。继续？';
      if(!await confirmInApp('开启局域网代理？',detail,start?'开启并启动端口':'开启共享',false)) return;
    }
    submitted=portsBusy=true;
    syncPortsSwitch();
    syncLanAddress();
    await api('/lan',{method:'POST',body:start?{enabled,start:true}:{enabled}});
  } catch(error){notify(error.message);}
  finally {
    if(submitted) {
      await refresh();
      portsBusy=false;
      // 设置页可能保留尚未提交的其他字段，只同步共享开关，不保存其他草稿。
      $('allowLan').checked=!!appState.settings.allowLan;
      document.dispatchEvent(new Event('portshunt:settings'));
    }
    lanSaving=false;
    syncPortsSwitch();
    syncLanAddress();
  }
};
$('dashTest').onclick=()=>$('testButton').click();
$('dashStart').onclick=()=>$('serviceButton').click();
$('dashExpand').onclick=()=>{
  const open=!dashList.classList.contains('expanded');
  dashList.classList.toggle('expanded',open);
  $('dashExpand').setAttribute('aria-expanded',String(open));
  $('dashExpand').textContent=open?'收起列表':'展开列表';
};
dashSearch.oninput=()=>{dashList.scrollTop=0;renderPorts(dashboardPorts);};

function renderPorts(active) {
  dashboardPorts=active;
  syncLanAddress();
  const count=active.filter(n=>n.listening).length;
  $('listeningCount').textContent=`${count} / ${active.length}`;
  const empty=!active.length, system=appState.systemProxy;
  const liveSystem=system?.nodeId && system.port;
  if(active.length<=4)dashSearch.value='';
  const query=dashSearch.value.trim().toLowerCase();
  const matches=active.filter(n=>{
    const info=appState.portInfo?.[n.localPort];
    return !query || [n.name,n.localPort,info?.note,...(info?.tags||[])].join(' ').toLowerCase().includes(query);
  });
  $('dashboardCount').textContent=empty?'':`${query?matches.length:count} / ${active.length}`;
  $('dashboardCount').title=query?'匹配数 / 总数':'监听数 / 总数';
  $('portHeading').firstChild.textContent=empty?'本机入口 ':'固定端口 ';
  $('dashManage').hidden=empty;
  dashSearch.hidden=active.length<=4;
  $('dashExpand').hidden=matches.length<=4;
  if(active.length<=4 && dashList.classList.contains('expanded')) $('dashExpand').click();
  $('dashTest').hidden=!count;
  $('dashStart').hidden=empty || appState.running;
  $('dashCommands').hidden=!empty || !liveSystem;
  $('addPort').hidden=!empty || !appState.nodes.length;
  syncDashboardSwitches();
  let html;
  if(empty){
    // 未用多端口时改为系统入口快捷操作。即使没有任何订阅，仍可读取和复制局域网地址。
    const address='127.0.0.1:'+Number(system?.port);
    html=liveSystem
      ? `<div class="mini-port"><b>系统代理</b><button class="copy-address" data-copy="${address}" title="复制代理地址">${address} ⧉</button></div>`
      : `<div class="mini-port"><b>${appState.tun?.enabled?'仅 TUN 已接管流量':'系统代理已关闭'}</b><button class="link-button" data-system>${appState.nodes.length?'开启系统代理':'添加订阅'}</button></div>`;
  }else{
    html=matches.map(n=>{
      const info=appState.portInfo?.[n.localPort], health=fixedStatus(n);
      const shared=sharedPort(n);
      const address=escapeHtml(addressFor(n,shared && dashHost || '127.0.0.1'));
      const name=escapeHtml(info?.note||n.name);
      const hint=escapeHtml([n.name,...(info?.tags||[])].join(' · '));
      const first=n.firstDelayMs??n.delayMs;
      return `<div class="mini-port">
        <i role="img" aria-label="${n.listening?'已监听':'未监听'}" class="status-dot ${n.listening?'':'offline'}" title="${escapeHtml(health.detail)}"></i>
        <button class="port-name" data-manage="${Number(n.localPort)}" title="${hint}" translate="no">${name}</button>
        <button class="copy-address" data-copy="${address}" title="复制代理地址">${address} ⧉</button>
        <span title="${first>=0 && first!=null?'首连 '+Number(first)+' ms':''}">${escapeHtml(delayLabel(n))}</span></div>`;
    }).join('') || '<p class="no-match">没有匹配的端口</p>';
  }
  // 列表独立滚动。五秒轮询和测速结果变化都不应把用户带回第一个端口。
  if (html===portMarkup)return;
  const top=dashList.scrollTop, focus=document.activeElement;
  const selected=focus.closest?.('.mini-port')?.querySelector('[data-manage]')?.dataset.manage;
  portMarkup=html;
  dashList.innerHTML=html;
  dashList.scrollTop=top;
  if(selected){
    const row=dashList.querySelector(`[data-manage="${selected}"]`)?.closest('.mini-port');
    row?.querySelector(focus.hasAttribute('data-copy')?'[data-copy]':'[data-manage]')?.focus({preventScroll:true});
  }
}
dashList.addEventListener('click',e=>{
  if(!e.target.closest('[data-system]'))return;
  if(appState.nodes.length)$('proxyButton').click();
  else navigate('subscriptions');
});
