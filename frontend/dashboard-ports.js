'use strict';
// LAN 地址来自本机网卡。只有正在监听并允许共享的固定端口才能拼上这个 IP。
// 系统入口始终绑定回环，不把局域网网卡和系统代理的临时端口拼成不可用的地址。
let dashboardPorts=[], dashHost='', lanSaving=false, portMarkup;
const dashNetwork=$('dashNetwork'), dashList=$('dashboardRows'), dashSearch=$('dashSearch');
function syncDashboardLan(entries, error) {
  const old=dashHost;
  updateOptions(dashNetwork,entries.map(({interface:label,ip})=>[ip,label]));
  dashNetwork.hidden=entries.length<2;
  dashHost=dashNetwork.value;
  const copy=$('dashIp');
  copy.textContent=dashHost || '无局域网 IP';
  copy.disabled=!dashHost;
  if (dashHost) copy.dataset.copy=dashHost;
  else delete copy.dataset.copy;
  copy.title=error || (dashHost ? '复制局域网 IP' : '未找到私有 IPv4，请检查 Wi-Fi 或有线网络。');
  if(old!==dashHost) renderPorts(dashboardPorts);
}
dashNetwork.onchange=()=>{
  dashHost=dashNetwork.value;
  $('dashIp').dataset.copy=$('dashIp').textContent=dashHost;
  renderPorts(dashboardPorts);
};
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
  if(enabled && !confirm(monitorText('仅在可信网络中开启。局域网设备将能访问允许共享的固定端口，运行中的端口会重连。继续？'))) {
    syncDashboardSwitches();return;
  }
  lanSaving=portsBusy=true;
  syncPortsSwitch();
  try {
    await api('/lan',{method:'POST',body:{enabled}});
    // 设置页可能保留尚未提交的其他字段，只同步这个开关，不代用户保存草稿。
    $('allowLan').checked=enabled;
    document.dispatchEvent(new Event('portshunt:settings'));
  } catch(error){notify(error.message);}
  finally {
    await refresh();
    lanSaving=portsBusy=false;
    syncPortsSwitch();
    if($('allowLan').checked!==!!appState.settings.allowLan){
      $('allowLan').checked=!!appState.settings.allowLan;
      document.dispatchEvent(new Event('portshunt:settings'));
    }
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
      const shared=appState.settings.allowLan && !appState.pendingRestart && n.listening && n.lanAllowed!==false;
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
