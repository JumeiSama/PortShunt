'use strict';
// 局域网入口与系统代理共用端口和当前线路。下面的固定端口有独立的共享策略，
// 分配、筛选或重启节点都不能影响这里显示和复制的地址。
let dashboardPorts=[], dashHost='', lanSaving=false, portMarkup, lanError='';
const dashNetwork=$('dashNetwork'), dashList=$('dashboardRows'), dashSearch=$('dashSearch');
function syncDashboardLan(entries, error) {
  const old=dashHost;
  updateOptions(dashNetwork,entries.map(({interface:label,ip})=>[ip,label]));
  dashNetwork.hidden=entries.length<2;
  const active=appState.systemEntry?.lanIp;
  if(active && entries.some(item=>item.ip===active)) dashNetwork.value=active;
  dashHost=dashNetwork.value;
  lanError=error;
  if(old!==dashHost) renderPorts(dashboardPorts);
  else syncLanAddress();
}
dashNetwork.onchange=()=>{
  dashHost=dashNetwork.value;
  renderPorts(dashboardPorts);
};

function sharedPort(node) {
  return appState.settings.allowLan && appState.running && !appState.pendingRestart &&
    node.listening && node.localPort>0 && node.lanAllowed!==false;
}
function systemPort() {
  // 优先采用真实监听端口。尚未开启服务时也让用户提前看到可配置的完整地址。
  return appState.systemEntry?.port || appState.systemProxy?.port || appState.settings.systemPort || 7890;
}
function syncLanAddress() {
  const active=appState.systemEntry?.lanIp, host=active || dashHost;
  const address=host ? host+':'+systemPort() : '';
  const copy=$('dashIp');
  copy.textContent=address || '无局域网 IP';
  copy.disabled=!address || lanSaving;
  if(address && !lanSaving)copy.dataset.copy=address;
  else delete copy.dataset.copy;
  copy.title=!host ? lanError || '未找到私有 IPv4，请检查 Wi-Fi 或有线网络。' :
    active ? '复制代理地址' : '复制代理地址，开启局域网代理后可连接';
  // 共享中锁定实际网卡，避免切换网卡后把一个未监听的地址复制给另一台设备。
  dashNetwork.disabled=!!active || lanSaving;
  dashNetwork.title=active?'关闭局域网代理后可切换网卡':'局域网网卡';
  syncDashboardSwitches();
}
function syncDashboardSwitches(){
  const busy=portsBusy || !!restarting;
  const shared=!!appState.systemEntry?.lanIp;
  $('dashLan').setAttribute('aria-checked',String(shared));
  $('dashLan').disabled=lanSaving || (!shared && (savingPreferences || !dashHost));
  $('dashTest').disabled=busy || $('testButton').disabled || !!appState.pendingRestart;
  $('dashTest').textContent=$('testButton').disabled?'测速中…':'测速';
  $('dashStart').disabled=busy;
}
$('dashLan').onclick=async ()=>{
  if(lanSaving || $('dashLan').disabled)return;
  // 确认框期间网卡列表可能被轮询刷新。只提交用户看到的地址，后端再核对一次。
  const enabled=!appState.systemEntry?.lanIp,ip=dashHost,port=systemPort();
  lanSaving=true;
  syncLanAddress();
  try {
    if(enabled) {
      const info='同一网络的设备可通过 '+ip+':'+port+' 使用当前系统线路，无需密码。请仅在可信网络中开启。多端口代理不受影响。';
      if(!await confirmInApp('开启局域网代理？',info,'开启共享',false)) return;
    }
    const result=await api('/lan',{method:'POST',body:enabled?{enabled,ip,port}:{enabled}});
    // 先按后端实际返回的监听状态更新开关，防止较早发起的轮询覆盖本次操作。
    refreshSequence++;
    appState.systemEntry=result.systemEntry;
    await refresh();
  } catch(error){notify(error.message);void refresh();}
  finally {
    lanSaving=false;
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
  const liveSystem=appState.systemEntry?.port || (system?.nodeId && system.port);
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
    // 未分配节点端口时也可以使用系统入口，展示实际监听的回环地址。
    const address='127.0.0.1:'+Number(liveSystem);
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
