'use strict';
// 局域网入口与系统代理共用端口和当前线路。下面的固定端口有独立的共享策略，
// 分配、筛选或重启节点都不能影响这里显示和复制的地址。
let dashHost='', lanSaving=false, portMarkup, lanError='';
let manualHost='', defaultHost='';
const dashNetwork=$('dashNetwork'), dashList=$('dashboardRows');
function syncDashboardLan(entries, error) {
  const choices=entries.map(({interface:label,ip})=>[ip,label]);
  const recommended=entries.find(item=>!item.manualOnly)?.ip || '';
  // Windows 即使旧地址还在，也要在系统默认路由改变时跟随新出口。普通轮询保留用户
  // 手选的网卡；已开启共享时始终以实际监听为准，绝不能自动在新网络上开放端口。
  if ((appState.platform==='windows' && recommended!==defaultHost) ||
      !entries.some(item=>item.ip===manualHost)) manualHost='';
  defaultHost=recommended;
  if (entries.length && !recommended) choices.unshift(['','局域网网卡']);
  updateOptions(dashNetwork,choices);
  dashNetwork.hidden=choices.length<2;
  const active=appState.systemEntry?.lanIp;
  dashNetwork.value=active || manualHost || recommended;
  dashHost=dashNetwork.value;
  lanError=error;
  syncLanAddress();
}
dashNetwork.onchange=()=>{
  manualHost=dashHost=dashNetwork.value;
  syncLanAddress();
};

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
  const shared=!!appState.systemEntry?.lanIp;
  $('dashLan').setAttribute('aria-checked',String(shared));
  $('dashLan').disabled=lanSaving || (!shared && (savingPreferences || !dashHost));
  $('lanBadge').textContent=lanSaving?'切换中…':shared?'已开启':'已关闭';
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
// 不渲染不可见的几百个节点，轮询只更新摘要。端口号和名称来自同一版状态。
function renderPorts(active) {
  syncLanAddress();
  const count=active.filter(n=>n.listening).length;
  $('listeningCount').textContent=`${count} / ${active.length}`;
  $('dashboardCount').textContent=String(active.length);
  $('dashManage').dataset.tab=active.length?'selected':'all';
  $('dashPortSummary').textContent=active.length
    ? (active.length>4 ? `查看全部 ${active.length} 个端口` : '管理端口') : '选择节点';
  const html=active.slice(0,4).map(node=>{
    const tone=node.delayMs<0 ? "bad" : node.firstDelayMs==null ? "idle" : delayTone({delay:node.delayMs});
    const name=appState.portInfo?.[node.localPort]?.note || node.name;
    return `<span class="mini-port">
      <i class="status-dot ${node.listening?'':'offline'}" role="img" aria-label="${node.listening?'已监听':'未监听'}"></i>
      <b translate="no" title="${escapeHtml(name)}">${escapeHtml(name)}</b>
      <code>:${Number(node.localPort)}</code><span data-tone="${tone}">${escapeHtml(delayLabel(node))}</span></span>`;
  }).join('') || '<span class="no-match">尚未选择固定端口</span>';
  if (html!==portMarkup) {
    portMarkup=html;
    dashList.innerHTML=html;
  }
}
