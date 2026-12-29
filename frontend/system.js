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
const kindNames={select:'手动选择',smart:'智能选择','url-test':'自动测速',fallback:'故障转移','load-balance':'负载均衡'};
const modeNames={rule:'规则',global:'全局',direct:'直连'};
let systemBusy=false, choosingMember=false, renderedGroups='', previousSource='';
const expanded=new Set();
// 静态路径只取一次。所有平台都渲染相同的线条，不依赖闪电字符或系统表情字体。
const locateSvg=$('dashLocate').querySelector('svg').outerHTML;
const boltSvg='<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m13 2-10 12h8l-1 8 11-13h-8z"/></svg>';
function renderSystemProxy() {
  const {systemProxy:status={},catalog:menu={groups:[],source:'',mode:'rule'}}=appState;
  const active=!!status.nodeId;
  const health=hasSystem() ? appState.coreHealth : null;
  const issue=status.message || health?.warning || menu.issue;
  const upstream=health?.upstream;
  $('upstreamAlert').hidden=!upstream;
  $('upstreamAlertText').textContent=upstream || '';
  syncRestartButtons();
  $('lastRecovery').hidden=!health?.lastRecovery;
  $('lastRecovery').textContent=health?.lastRecovery || '';
  const direct=menu.mode==='direct';
  const custom=appState.advanced?.profiles?.find(s=>s.id===menu.source);
  const sub=custom || appState.subscriptions.find(s=>s.id===menu.source);
  if(!hasSystem() || direct || liveGroups.source!==menu.source) liveGroups={};
  const select=$('systemSource');
  // 只向系统入口追加组合配置，节点管理页的来源筛选仍按真实订阅分组。
  const choices=sourceOptions();
  for(const p of appState.advanced?.profiles || []) choices.push([p.id,(window.psT?.('自定义') || '自定义')+' · '+p.name]);
  updateOptions(select,choices.length?choices:[['','暂无订阅或节点']]);
  select.value=menu.source;
  // 标题栏收起时省略超长名称，悬停可读完整订阅名。手动导入等系统选项
  // 没有被截断的用户名称，继续使用其本地化的原生选项。
  const sourceTitle=sub ? select.selectedOptions[0]?.text || '' : '';
  if (select.title!==sourceTitle) select.title=sourceTitle;
  select.disabled=systemBusy || !choices.length || status.pending;
  $('previewEffective').disabled=systemBusy || !menu.source;
  const toggle=$('proxyButton');
  const restore=status.pending || active;
  // 切换组成员只改变出口。继续显示实际的系统开关，避免插入一整行进度提示推移列表。
  const changingSystem=systemBusy && !choosingMember;
  toggle.toggleAttribute('data-choosing',choosingMember);
  toggle.disabled=systemBusy || (!restore && !!status.message);
  toggle.title=status.pending?'恢复原设置':active?'关闭系统代理':'开启系统代理';
  toggle.setAttribute('aria-checked',String(active));
  toggle.classList.toggle('warning',!!(status.pending || issue));
  $('systemState').textContent=changingSystem?'切换中…':status.pending?'待恢复':issue?'需检查':active?'已开启':'已关闭';
  for(const button of $('modes').children) {
    button.setAttribute('aria-pressed',String(button.dataset.mode===menu.mode));
    button.disabled=systemBusy;
  }
  const match = menu.mode==='rule' && menu.catchall;
  const warning=menu.skipped && menu.mode==='rule'?` 有 ${menu.skipped} 项规则或分组未导入，请核对订阅。`:'';
  $('systemHint').textContent=restarting==='system'?'正在准备新内核并检查本机入口…':changingSystem?'正在应用系统代理设置…':issue || warning;
  $('systemHint').hidden=!$('systemHint').textContent;
  $('systemHint').classList.toggle('warning',Boolean(issue || warning));
  resetMeasurements();
  const labels=new Map([['DIRECT','直连'],['REJECT','拒绝'],['REJECT-DROP','丢弃']]);
  const nodes=new Map(appState.nodes.map(n=>[n.id,n]));
  const sourceNames=new Map(appState.subscriptions.map(s=>[s.id,s.name]));
  for (const n of nodes.values()) {
    const source=sourceNames.get(n.subscriptionId) || window.psT?.('手动导入') || '手动导入';
    labels.set(n.id,custom?n.name+' · '+source:n.name);
  }
  const groups=new Map(menu.groups.map(g=>[g.id,g]));
  for(const group of menu.groups)labels.set(group.id,group.name);
  const describe=id=>labels.get(id)||'未选择';
  const runtime=hasSystem()&&liveGroups.source===menu.source?liveGroups:{};
  const sorted=isEnabled('sortDelay'), hideTimeout=isEnabled('hideTimeout');
  const route = group => resolveRoute(group,groups,runtime,describe);
  // 内部选择器仍负责全局模式、用户规则和没有 MATCH 的订阅。将它移至紧凑控件，
  // 保留旧选择和未归组节点；只有裸节点订阅才需要显示整张可选节点列表。
  const root = groups.get('default');
  const imported = menu.groups.filter(g=>g!==root);
  const visible = imported.length ? imported : menu.groups;
  const picker = $('routeChoice');
  const explicit = !!match && !appState.settings.rules?.some(r=>r.action==='proxy');
  picker.parentElement.hidden = !root || direct || explicit;
  $('routeLabel').textContent = menu.mode==='global'?'全局出口':match?'自定义规则出口':'兜底出口';
  if (root && !direct && !explicit) {
    updateOptions(picker,root.members.map(id=>[id,describe(id)]));
    picker.value=root.selected;
    picker.disabled=systemBusy;
  }
  // 规则模式可能有多条实际路径，卡片与定位只表示 MATCH，具体请求可在实时连接查看。
  currentRoute = route(direct ? undefined : match ? groups.get(match) : root);
  if (match && groups.has(match)) currentRoute.names.unshift(describe(match));
  if (match && !groups.has(match)) {
    currentRoute = {steps:[],leaf:match,names:[describe(match)],text:describe(match)};
  }
  currentRoute.node = nodes.get(currentRoute.leaf);
  if (currentRoute.node && (!currentRoute.steps.length || (imported.length && currentRoute.steps.at(-1).group==='default'))) {
    const containing = visible.find(g=>g.members.includes(currentRoute.leaf));
    currentRoute.location = containing ? {group:containing.id, choice:currentRoute.leaf} : {control:explicit?'systemSource':'routeChoice'};
  }
  window.psRouting?.showPath(currentRoute,direct);
  // 订阅和快捷操作已移到标题旁。只有出口选择、代理链或告警有内容时
  // 才保留下面的线路面板，避免常用的规则模式出现一条空白卡片。
  const panel=picker.closest('.system-panel');
  panel.hidden=![...panel.children].some(child=>!child.hidden);
  renderDashboard(menu,sub,status);
  $('dashLocate').title = !currentRoute.steps.length && !currentRoute.location ? '管理线路' : hasSystem()?'定位当前节点':'定位已选节点';
  $('dashLocate').setAttribute('aria-label',$('dashLocate').title);
  $('groupTest').disabled = !delayRun && (direct || !menu.groups.length);
  $('delayUrl').disabled = $('resetDelay').disabled = !!delayRun;
  if(menu.source!==previousSource){expanded.clear();previousSource=menu.source;$('groupSearch').value='';}
  if (direct || !visible.length) $('groupCount').textContent=0;
  const query=$('groupSearch').value.trim().toLowerCase();
  $('groupTest').textContent = delayRun ? '取消测速' : query ? '测试匹配节点' : '全部测速';
  const variant=groupIcons.style(menu.source);
  const key=JSON.stringify([variant,runtime.groups,sorted,hideTimeout,menu,[...labels],query,[...expanded],changingSystem,resultVersion]);
  if(key===renderedGroups)return;
  renderedGroups=key;
  // 只绘制展开组，几百个节点被多个分组引用时仍然可以轻量浏览。
  const list=$('groupList');
  if(direct || !menu.groups.length){
    list.innerHTML=direct?'<div class="panel empty-state">直连模式已保留原有选择。切回规则或全局模式即可使用代理组。</div>':'<div class="panel empty-state">请先在订阅管理中导入订阅。旧订阅请刷新一次，以获取代理组和用量。</div>';
    return;
  }
  // 测速、内核轮询和选择节点都会刷新列表。按订阅、筛选条件和组 ID 保存组内位置，
  // 避免重绘后跳回数百个节点的开头，切换订阅则从第一项开始。
  const scope = JSON.stringify([menu.source,query,sorted,hideTimeout]);
  const focus=list.contains(document.activeElement) ? document.activeElement.dataset : null;
  const owner=focus?.measure && document.activeElement.closest('.members')?.dataset.owner;
  const offsets = new Map();
  if (list.dataset.scope===scope) {
    for (const grid of list.querySelectorAll('.members')) offsets.set(grid.dataset.owner,grid.scrollTop);
  }
  list.dataset.scope=scope;
  let shown=0;
  list.innerHTML=visible.map(group=>{
    const title = group===root ? '全部节点' : group.name;
    const matches=title.toLowerCase().includes(query);
    const open=!!query||expanded.has(group.id), manual=group.kind==='select';
    const id=escapeHtml(group.id);
    const targets = new Map();
    // 只隐藏明确超时的样本，保留未测、一般失败和慢但可用的节点。
    // 分组可能有独立的目标地址，不能只凭节点 ID 过滤其它组的同名结果。
    const members=group.members.filter(item=>{
      if (!matches && !describe(item).toLowerCase().includes(query)) return false;
      if (!open && !hideTimeout) return true;
      const target=probeTarget(item,group.id,groups,nodes,runtime);
      targets.set(item,target);
      return !hideTimeout || !timedOut(measured.get(target?.key));
    });
    if (!members.length) return '';
    shown++;
    const score=item=>measured.get(targets.get(item)?.key)?.delay || Infinity;
    if(open && sorted && !delayRun) members.sort((a,b)=>score(a)-score(b));
    const items=open?members.map(item=>{
      const selected=(manual||group.kind==='smart'?group.selected:runtime.groups?.[group.id])===item;
      const type=appState.advanced?.broken?.[item] || nodes.get(item)?.protocol.toUpperCase() || (groups.has(item)?'代理组':'内置策略');
      const target=targets.get(item), sample = measured.get(target?.key), name = escapeHtml(describe(item));
      // 选择和测速是两个同级按钮，自动组只锁定选择，测速不会触发切换。
      return `<div class="member-tile"><button class="member" aria-pressed="${selected}" data-group="${id}" data-member="${escapeHtml(item)}" ${!manual||changingSystem?'disabled':''}><b>${groupIcons.label(describe(item),variant,!groups.has(item))}</b><small>${escapeHtml(type)}</small>${selected?'<i>✓</i>':''}</button>
        ${target?`<button class="probe" data-tone="${delayTone(sample)}" data-measure="${escapeHtml(target.key)}" data-target-group="${escapeHtml(target.group || '')}" data-probe="${escapeHtml(target.id)}" title="${escapeHtml(delayHint(sample, '单独测试该节点'))}" aria-label="测试 ${name} 延迟" ${singleProbes.has(target.key)?'disabled':''}>${sample?delayText(target.key):boltSvg}</button>`:''}</div>`;
    }).join(''):'';
    const label=escapeHtml(title), path=route(group);
    // 仅重绘确属代理组的路径段，普通节点、内置动作和链路仍沿用原文本。
    const routeText=path.names.map((name,i)=>groupIcons.label(name,variant,!groups.has(path.steps[i]?.choice))).join(' → ') || escapeHtml(path.text);
    return `<article class="panel group"><div class="group-top">
      <button class="group-summary" data-expand="${id}" aria-expanded="${open}">
        <span><b>${groupIcons.label(title,variant)}</b><small><em>${kindNames[group.kind]}</em><span>${routeText}</span></small></span>
        <span class="member-count">${members.length}</span>
      </button>
      <div class="group-actions icon-tools">
        <button class="icon-action" data-locate-group="${id}" title="定位当前节点" aria-label="定位「${label}」当前节点">${locateSvg}</button>
        <button class="icon-action group-probe" data-test-group="${id}" title="测试本组延迟" aria-label="测试「${label}」延迟" ${delayRun?'disabled':''}>${boltSvg}</button>
      </div>
      <button class="icon-action group-arrow" data-fold-group="${id}" aria-expanded="${open}" aria-label="展开或收起「${label}」"><svg viewBox="0 0 20 20" aria-hidden="true"><path d="m5 8 5 5 5-5"/></svg></button>
      </div>${open?`<div class="group-body"><div class="members" data-owner="${id}">${items}</div></div>`:''}</article>`;
  }).join('') || '<div class="panel empty-state">没有匹配的代理组或节点</div>';
  $('groupCount').textContent=shown;
  for (const grid of list.querySelectorAll('.members')) grid.scrollTop=offsets.get(grid.dataset.owner) || 0;
  // 原生按钮在重建后会失焦。按组 ID 恢复焦点，避免键盘用户从页面开头重新定位。
  if (focus) {
    for (const attr of ['expand','foldGroup','locateGroup','testGroup','member','measure']) {
      if (!focus[attr]) continue;
      const key=attr.replace(/[A-Z]/g,c=>'-'+c.toLowerCase());
      const parent=owner ? `[data-owner="${CSS.escape(owner)}"] ` : focus.group ? `[data-group="${CSS.escape(focus.group)}"]` : '';
      list.querySelector(`${parent}[data-${key}="${CSS.escape(focus[attr])}"]`)?.focus({preventScroll:true});
      break;
    }
  }
  if (located && located.source===menu.source && located.leaf===currentRoute.leaf && !query) {
    const target=list.querySelector(located.selector);
    if (target && (!located.choice || target.getAttribute('aria-pressed')==='true')) (target.closest('.member-tile') || target).classList.add('located');
    else located=null;
  } else located=null;
}
// 只给发生变化的组做动画。关闭时先保留节点，过渡结束再释放；连续点击
// 从当前高度折返。后台刷新、测试逐条返回或用户启用减少动效时不重播。
function toggleGroup(id, button) {
  const article=button.closest('.group'), old=article.querySelector('.group-body');
  const open=article.querySelector('.group-summary').getAttribute('aria-expanded')!=='true';
  const start=old?.getBoundingClientRect().height || 0;
  old?.getAnimations().forEach(animation=>animation.cancel());
  if ($('groupSearch').value) $('groupSearch').value='';
  if (open) {
    expanded.add(id);
    renderSystemProxy();
  } else expanded.delete(id);
  const header=$('groupList').querySelector(`[data-expand="${CSS.escape(id)}"]`)?.closest('.group');
  const body=header?.querySelector('.group-body');
  if (!body || !body.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    renderSystemProxy();
    return;
  }
  for (const control of header.querySelectorAll('[aria-expanded]')) control.setAttribute('aria-expanded',String(open));
  body.inert=!open;
  const height=body.scrollHeight;
  const animation=body.animate([{height:start+'px',opacity:start?1:0},{height:(open?height:0)+'px',opacity:open?1:0}],
    {duration:open?210:160,easing:'cubic-bezier(.22,.72,.24,1)'});
  animation.onfinish=()=>{if (!open && body.isConnected && !expanded.has(id)) renderSystemProxy();};
}
async function changeSystem(body) {
  if(systemBusy)return;
  choosingMember=body.action==='select';
  if (!choosingMember) liveGroups={};
  systemBusy=true; pollSerial++; renderSystemProxy();syncTun();
  try {await api('/system-proxy',{method:'POST',body});}
  catch(error){notify(error.message);}
  finally {systemBusy=choosingMember=false;await refresh();renderSystemProxy();pollGroups();}
}
$('proxyButton').onclick=()=>{
  const status=appState.systemProxy || {};
  if(status.pending || status.nodeId) return changeSystem({action:'disable'});
  if (!appState.catalog?.groups.length && appState.catalog?.mode!=='direct') {
    navigate('subscriptions'); return notify('请先导入订阅或节点');
  }
  return changeSystem({action:'enable'});
};
$('routeChoice').onchange=e=>changeSystem({action:'select',source:appState.catalog.source,group:'default',member:e.target.value});
$('systemSource').onchange=e=>changeSystem({action:'source',source:e.target.value});
$('modes').onclick=e=>{if(e.target.dataset.mode)changeSystem({action:'mode',mode:e.target.dataset.mode})};
function isEnabled(id) {return $(id).getAttribute('aria-pressed')==='true';}
for (const id of ['sortDelay','hideTimeout']) {
  $(id).onclick=()=>{
    $(id).setAttribute('aria-pressed',String(!isEnabled(id)));
    renderSystemProxy();
  };
}
function setGroupSearch(open) {
  $('openGroupSearch').setAttribute('aria-expanded',String(open));
  $('openGroupSearch').hidden=open;
  $('groupSearchBox').hidden=!open;
  if (!open) { $('groupSearch').value=''; renderSystemProxy(); }
  $(open?'groupSearch':'openGroupSearch').focus();
}
$('openGroupSearch').onclick=()=>setGroupSearch(true);
$('closeGroupSearch').onclick=()=>setGroupSearch(false);
$('groupSearch').onkeydown=event=>{
  if (event.key==='Escape' && !event.isComposing) {
    event.preventDefault();
    setGroupSearch(false);
  }
};
$('groupSearch').oninput=renderSystemProxy;

// 提示层独立于可能裁剪内容的面板。优先靠右，窗口边缘改到下方，
// 不挪动光标下的按钮。文本来自当前语言的可访问名称，键盘也能看到。
function attachHint(control, description) {
  const hint=$('actionHint');
  const hide=()=>{ if (hint.owner===control) { hint.hidden=true; hint.owner=null; } };
  const show=()=>{
    hint.owner=control;
    hint.textContent=description?.() || control.getAttribute('aria-label');
    hint.hidden=false;
    const r=control.getBoundingClientRect(), w=hint.offsetWidth,h=hint.offsetHeight;
    const right=r.right+8+w<=innerWidth-8;
    const x=right?r.right+8:Math.min(innerWidth-w-8,r.left);
    const y=right?r.top+(r.height-h)/2:r.bottom+6;
    hint.style.left=Math.max(8,x)+'px';
    hint.style.top=(y+h+8>innerHeight?Math.max(8,r.top-h-6):Math.max(8,y))+'px';
  };
  control.addEventListener('mouseenter',show);
  control.addEventListener('focus',()=>{if(control.matches(':focus-visible'))show();});
  for (const type of ['mouseleave','blur','click']) control.addEventListener(type,hide);
}
for(const button of document.querySelectorAll('.routing-shortcuts button,.group-filters > button,#openLocalFiles,#openNodeImport')) attachHint(button);
for (const type of ['scroll','resize','blur']) window.addEventListener(type,()=>{$('actionHint').hidden=true;},true);
document.addEventListener('keydown',e=>{if(e.key==='Escape')$('actionHint').hidden=true;});
$('groupList').onclick=e=>{
  const button=e.target.closest('button');if(!button)return;
  const {group,member,probe,testGroup,locateGroup}=button.dataset;
  const expand=button.dataset.expand || button.dataset.foldGroup;
  if (locateGroup) return locateCurrent(locateGroup);
  if (probe) return measure([buttonTarget(button)],true);
  if (testGroup) {
    const ids = collectMembers(testGroup);
    if (!ids.length) return notify('此组没有可测节点');
    return measure(ids);
  }
  if (expand) {
    toggleGroup(expand,button);
  } else if(member)changeSystem({action:'select',source:appState.catalog.source,group,member});
};

// 系统来源可以是跨订阅组合或手动节点。这个入口只提供运行配置的读取接口，
// 不把它们伪装成可编辑的订阅，也不向窗口读取带有订阅凭据的原文。
$('previewEffective').onclick=()=>{
  const id=appState.catalog?.source;
  if (!id) return;
  if (!window.openProfileEditor) return notify('编辑器尚未就绪，请重新打开窗口');
  const name=$('systemSource').selectedOptions[0]?.textContent || '';
  window.openProfileEditor({id,name},{
    previewOnly:true,
    post:(_,body,signal)=>api('/subscriptions/document',{method:'POST',body,signal})
  });
};

// 架构以安装包内已校验的清单为准。浏览器的 UA 在模拟运行时可能报告宿主架构，
// 缺少清单或系统名不符时只显示系统，避免用户按错误的架构下载更新。
function desktopPlatformLabel(platform,target){
  const [os,arch]=String(target||'').split('-');
  if(platform==='macos')return os==='darwin' && arch==='arm64'?'macOS · Apple Silicon':'macOS';
  const label=platform==='windows'?'Windows':platform==='linux'?'Linux':'';
  if(!label || os!==platform)return label;
  return label+(arch==='arm64'?' · ARM64':arch==='amd64'?' · x64':'');
}

// Windows 标题栏点击与原生窗口行为共用关闭事件，保留“关闭到托盘”偏好。
let windowsReady=false;
function syncPlatform(){
  const label=desktopPlatformLabel(appState.platform,appState.cores?.target);
  if($('platformLabel').textContent!==label)$('platformLabel').textContent=label;
  if(appState.platform!=='windows'||windowsReady)return;
  windowsReady=true;
  $('titlebar').hidden=false;
  document.body.classList.add('windows');
  // Windows 端口页只提供本机地址。直接移除整个控件，轮询或启用共享都不会让它重新出现。
  $('addressPicker').remove();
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
    if(e.defaultPrevented || $('keyDialog').open)return;
    if(e.key==='F11' || (e.key==='Escape' && document.querySelector('[data-window=fullscreen]').getAttribute('aria-pressed')==='true' && !document.querySelector('dialog[open]'))){e.preventDefault();control('fullscreen');}
  });
  let timer;
  window.addEventListener('resize',()=>{clearTimeout(timer);timer=setTimeout(()=>control('status'),120)});
  control('status');
}
