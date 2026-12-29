"use strict";

const $ = (id) => document.getElementById(id);
const picked = new Set();
let appState = { settings: { allowLan: false, systemPort: 7890, basePort: 20001, theme: "system" }, nodes: [], subscriptions: [], running: false };
let toastTimer = 0;
let settingsDirty = false;

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (character) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character]);
}

async function api(path, options = {}) {
  const response = await fetch(`/api${path}`, {
    signal: options.signal,
    method: options.method || "GET",
    headers: options.body === undefined ? {} : { "Content-Type": "application/json", "X-PortShunt-UI": window.__PORTSHUNT_UI__ || "1", ...(["/backup","/ports/export","/ports/import","/ports/policy","/subscriptions/document","/subscriptions/refresh","/subscriptions/review","/settings/pac","/import/preview","/subscriptions/share"].includes(path)?{"X-PortShunt-Editor":window.__PORTSHUNT_EDITOR__||""}:{}) },
    body: options.body === undefined ? undefined : JSON.stringify(options.body),
  });
  const value = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(value.error || `请求失败 (${response.status})`);
  return value;
}

function notify(message) {
  const toast = $("toast");
  toast.textContent = message;
  toast.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove("show"), 2600);
}

function applyTheme(mode) {
  const effective = mode === "system" ? (matchMedia("(prefers-color-scheme: dark)").matches ? "black" : "white") : mode;
  document.documentElement.dataset.themeMode = mode;
  document.documentElement.dataset.theme = effective;
  localStorage.setItem("portshunt-theme", mode);
  $("themeMode").value = mode;
  const action = ["black","pure-black"].includes(effective) ? "切换到浅色" : "切换到深色";
  $("toggleTheme").title = action;
  $("toggleTheme").setAttribute("aria-label",action);
  document.querySelectorAll("[data-pick-theme]").forEach((button) => {
    button.setAttribute("aria-pressed", String(button.dataset.pickTheme === mode));
  });
}

const systemTheme = matchMedia("(prefers-color-scheme: dark)");
systemTheme.addEventListener?.("change", () => {
  if ((localStorage.getItem("portshunt-theme") || "system") === "system") applyTheme("system");
});

// 面包屑直接复用当前页面标题，避免导航改名后仍显示旧文案。
// 切换页面时复用标题栏，不在内容区重复页面名称或为标题单独预留高度。
const pageActions = new Map();
for (const heading of document.querySelectorAll('.page-heading')) {
  pageActions.set(heading.parentElement.id, heading);
  heading.hidden = !heading.parentElement.classList.contains('active');
  $("pageActions").append(heading);
}
function navigate(view) {
  const page = $(`view-${view}`);
  if (!page) return;
  document.querySelectorAll(".view").forEach((element) => element.classList.toggle("active", element === page));
  selectNavigation(view);
  for(const heading of pageActions.values()) heading.hidden = heading !== pageActions.get(page.id);
  if(view==='dashboard') refreshTraffic();
  if(appState.catalog) syncExitSelection(appState.catalog);
  if(view==='system'||view==='dashboard') pollGroups();
  if (view === "subscriptions") showSubscriptionSection("subscriptionList");
  const scrollArea = document.querySelector(".windows .app-shell") || window;
  scrollArea.scrollTo(0, 0);
  refreshLan();
  if(view==="connections") pollConnections();
  if(view==="history") loadHistory();
  if(view==="routing") loadRules();
  if(view==="settings") { loginItem(); networkService(); }
}

// 自启动状态直接从操作系统读取，避免在外部修改登录项后仍显示旧值。
async function loginItem(enable) {
  const field = $("autoStart");
  field.disabled = true;
  try {
    const result = await api("/autostart", {method: "POST", body: {enable}});
    field.checked = result.enabled;
    $("loginHint").textContent = "登录后自动打开应用。切换后立即生效。";
    field.disabled = false;
  } catch (error) {
    if (enable !== undefined) field.checked = !enable;
    $("loginHint").textContent = error.message;
    field.disabled = enable === undefined;
  }
}
$("autoStart").onchange = event => loginItem(event.target.checked);

const restoreToggle = $("restoreSystemProxy");
let savingRestore = false;
function syncRestorePreference() {
  if (savingRestore) return;
  restoreToggle.checked = !!appState.settings.restoreSystemProxy;
  restoreToggle.disabled = false;
}
restoreToggle.onchange = async () => {
  savingRestore = true;
  restoreToggle.disabled = true;
  try {
    const enabled = await api("/settings/restore-system-proxy", {method:"POST", body:restoreToggle.checked, signal:AbortSignal.timeout(10000)});
    refreshSequence++;
    appState.settings.restoreSystemProxy = enabled;
  } catch (error) {
    notify("未能保存系统代理恢复设置，" + error.message);
    void refresh();
  } finally {
    savingRestore = false;
    syncRestorePreference();
    document.dispatchEvent(new Event("portshunt:settings"));
  }
};

// 关窗行为和登录启动一样立即生效。只提交这个开关，避免顺带保存未完成的网络配置。
const closeToggle = $("hideOnClose");
let savingClose = false;
function syncClosePreference() {
  if (savingClose) return;
  closeToggle.checked = appState.settings.hideOnClose ?? true;
  closeToggle.disabled = false;
  // Linux 桌面未必安装了托盘扩展。第二次打开会把请求交给原有进程并显示窗口。
  const backgroundHint = {
    windows: "代理继续运行。左键单击托盘图标打开窗口，右键选择退出。",
    linux: "代理继续运行。可通过托盘菜单或再次启动 PortShunt 打开窗口。",
    macos: "代理继续运行，程序坞图标隐藏。可从菜单栏打开窗口或退出。"
  };
  const hint = closeToggle.checked ? backgroundHint[appState.platform] || ""
    : "关闭窗口将退出 PortShunt 并停止代理。";
  if ($("closeHint").textContent !== hint) $("closeHint").textContent = hint;
  const button = document.querySelector('[data-window="close"]');
  button.title = closeToggle.checked ? "关闭到托盘" : "退出 PortShunt";
  button.setAttribute("aria-label", button.title);
}
closeToggle.onchange = async () => {
  const next = closeToggle.checked;
  savingClose = true;
  closeToggle.disabled = true;
  try {
    const enabled = await api("/settings/hide-on-close", {method:"POST", body:next, signal:AbortSignal.timeout(10000)});
    // 丢弃写入前发起的轮询，避免响应倒序时短暂显示旧值。
    refreshSequence++;
    appState.settings.hideOnClose = enabled;
  } catch (error) {
    notify("未能保存关窗设置，" + error.message);
    void refresh();
  } finally {
    savingClose = false;
    syncClosePreference();
    document.dispatchEvent(new Event("portshunt:settings"));
  }
};

document.querySelectorAll("[data-view]").forEach((button) => button.addEventListener("click", () => navigate(button.dataset.view)));
document.querySelectorAll("[data-goto]").forEach((button) => button.addEventListener("click", () => { if (button.dataset.tab) setScope(button.dataset.tab); navigate(button.dataset.goto); }));

// 网卡可能在睡眠、换 Wi-Fi 后改变。只在相关页面随状态轮询读取，不把地址写进配置或备份。
let readingLan = false;
async function refreshLan() {
  if (readingLan || !($("view-dashboard").classList.contains("active") ||
    ($("addressPicker") && $("view-nodes").classList.contains("active")))) return;
  readingLan = true;
  let entries = [], error = "";
  try { entries = await api("/lan"); }
  catch (e) { error = e.message; }
  finally { readingLan = false; }

  syncDashboardLan(entries, error);
  const select = $("addressHost");
  if (!select) return;
  const previous = select.value;
  const choices = [["127.0.0.1", "本机 · 127.0.0.1"]];
  if (appState.settings.allowLan) {
    for (const item of entries) choices.push([item.ip, item.interface + " · " + item.ip]);
  }
  updateOptions(select, choices);
  $("addressPicker").hidden = choices.length === 1;
  // 选中的地址消失或关闭共享时，表格回到回环地址，不能静默换成另一块网卡。
  if (previous !== select.value) renderNodes();
}
$("addressHost").onchange = () => renderNodes();
// 表格和导出必须使用同一主机。首页的局域网入口与固定端口的监听权限相互独立。
function portAddressHost() { return $("addressHost")?.value || "127.0.0.1"; }
function addressFor(node, host = "127.0.0.1") { return node.localPort ? `${host}:${node.localPort}` : "未分配"; }
// 部分节点允许自动切到别的订阅。用当前出口的到期时间解释实测失败，
// 不凭日期跳过网络请求，也不把一条仍能收到 204 的线路误判为失效。
function expiredExit(node) {
  const selected = appState.advanced?.ports?.[node.id]?.selected;
  const exit = selected ? appState.nodes.find(n=>n.id===selected) : node;
  const expiry = appState.subscriptions.find(s=>s.id===exit?.subscriptionId)?.quota?.expire;
  return expiry>0 && Date.now()>=expiry*1000;
}
function delayLabel(node) {
  if (node.delayMs == null) return "未测试";
  if (node.delayMs < 0) return expiredExit(node) ? "订阅已到期" : "连接失败";
  // 旧版只保存首轮值，没法证明连接复用。主读数与首页、托盘采用相同口径。
  return node.firstDelayMs == null ? "仅首连" : node.delayMs + " ms";
}
// 本地握手只能确认内核接收请求。拨号结果由实际连接产生，空闲时不推断远端可用。
function fixedStatus(node) {
  const blocked=appState.advanced?.blocked?.[node.id];
  if(blocked)return {status:"链路已阻断",detail:blocked};
  const h=appState.portsHealth, event=h?.events?.[node.localPort];
  const fault=h?.local;
  const status=node.needsImport?'需重新导入':fault?'等待恢复':!node.listening?'未监听':
    event && !event.ok && event.age<60?'拨号失败':event?.ok && event.age<60?(node.delayMs<0?'已建立连接':'拨号成功'):'监听中';
  const detail=[node.needsImport?'旧记录缺少代理参数，请刷新订阅或重新导入':fault,
    event && (event.time+' · '+(event.ok?'最近拨号成功':'最近拨号失败')),
    event?.ok && event.failure && ('上次失败 '+event.failure)].filter(Boolean).join(' · ');
  return {status,detail:detail||status};
}
// 工具栏与表格都使用同一份内联图形。只读取静态 SVG，避免字形、字宽随
// Windows 字体回退而变化，也避免每次渲染节点时重复查询和序列化路径。
const favoriteIcon = $("favoritesOnly").querySelector("svg").outerHTML;
function portDelay(node) {
  const ms = node.delayMs;
  const value = escapeHtml(delayLabel(node));
  if (ms < 0 && node.enabled && expiredExit(node)) {
    return `<td class="delay-bad">${value}<button class="link-button fix-exit" data-manage="${Number(node.localPort)}" title="保留端口并选择其他上游">更换节点</button></td>`;
  }
  if (ms == null || ms < 0) return `<td class="${ms < 0 ? "delay-bad" : "muted"}">${value}</td>`;
  // 成功收到 204 只表示可达。慢速的成功值也要有提示，不能把数秒的延迟染成绿色。
  const tone = "delay-" + delayTone({delay:ms});
  if (node.firstDelayMs == null) return `<td class="port-delay muted" title="首连 ${escapeHtml(ms)} ms">${value}</td>`;
  const title = "首连 " + node.firstDelayMs + " ms";
  return `<td class="port-delay ${tone}" title="${escapeHtml(title)}">${value}</td>`;
}

function nodeRow(node, selectable) {
  const id = escapeHtml(node.id);
  // 选择网卡只影响允许共享的端口，不能给单独设为“仅本机”的端口展示局域网地址。
  const host = node.lanAllowed===false ? "127.0.0.1" : portAddressHost();
  const address = node.localPort ? `<button class="copy-address" data-copy="${escapeHtml(addressFor(node, host))}" title="复制代理地址">${escapeHtml(addressFor(node, host))} ⧉</button>` : "<span class=muted>未分配</span>";
  const fixed=selectable && scope==="selected";
  const health=fixedStatus(node);
  const info=appState.portInfo?.[node.localPort];
  const source = node.subscriptionId ? appState.subscriptions.find((sub) => sub.id === node.subscriptionId)?.name || "订阅" : "手动导入";
  return `<tr data-node="${id}">
    ${selectable ? `<td><input class="node-select" type="checkbox" value="${id}" ${picked.has(node.id) ? "checked" : ""} aria-label="选择 ${escapeHtml(node.name)}"></td>` : `<td><span class="status-dot ${node.listening ? "" : "offline"}" title="${node.listening ? "运行中" : "未监听"}"></span></td>`}
    ${selectable ? `<td><input class="toggle node-toggle" type="checkbox" role="switch" ${node.enabled ? "checked" : ""} aria-label="分配端口 ${escapeHtml(node.name)}"></td>` : ""}
    <td><div class="node-identity">${selectable ? `<button class="star" data-star="${id}" aria-pressed="${Boolean(node.favorite)}" title="${node.favorite ? "取消收藏" : "收藏节点"}" aria-label="收藏 ${escapeHtml(node.name)}">${favoriteIcon}</button>` : ""}<div class="node-lines"><div class="node-name" title="${escapeHtml(node.name)} · ${escapeHtml(node.server)}:${node.remotePort}">${escapeHtml(node.name)}</div><div class="node-meta"${node.subscriptionId?' translate="no"':''}>${escapeHtml(source)}${selectable&&!node.subscriptionId?` <button class="node-edit" data-edit-node="${id}">编辑</button>`:''}</div>${fixed?portAction(node.localPort,info)+(window.psRouting?.row(node)||''):''}</div></div></td>
    <td><span class="protocol-tag">${escapeHtml(node.protocol.toUpperCase())}</span>${fixed || node.needsImport?'<small class="port-live" title="'+escapeHtml(health.detail)+'">'+health.status+'</small>':''}</td>
    ${fixed?'<td class="meter-cell" data-meter="'+Number(node.localPort)+'"></td>':'<td class="server-cell" title="'+escapeHtml(node.server)+':'+node.remotePort+'"><span>'+escapeHtml(node.server)+':'+node.remotePort+'</span></td>'}
    ${selectable ? `<td>${node.localPort ? `<button class="port-input" data-edit-node="${id}" title="修改端口">${escapeHtml(node.localPort)}</button>` : `<span class="muted">未选择</span>`}</td>` : `<td>${escapeHtml(node.localPort || "—")}</td>`}
    <td>${address}${fixed?'<div data-ip="'+Number(node.localPort)+'" class="exit-ip"></div>':''}</td>${portDelay(node)}
  </tr>`;
}

// 两页共用切换逻辑，分别记忆偏好。切换时只改变布局，保留原生开关、勾选、
// 单独测速和正在执行的请求。按钮图形与读屏名称都描述下一次点击的目标视图。
function bindGroupLayout(id, root, fallback) {
  const button = $(id), key = 'portshunt-'+id;
  const icons = {
    list:'<path d="M4 6h1m4 0h11M4 12h1m4 0h11M4 18h1m4 0h11"/>',
    cards:'<path d="M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z"/>'
  };
  function apply(layout) {
    const cards = layout==='cards';
    root.dataset.layout = layout;
    button.title = cards?'切换为列表视图':'切换为卡片视图';
    button.setAttribute('aria-label',button.title);
    button.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true">'+(cards?icons.list:icons.cards)+'</svg>';
  }
  const saved = localStorage.getItem(key);
  apply(['cards','list'].includes(saved)?saved:fallback);
  button.onclick = () => {
    // 多个组可同时滚动。切换列数时按原可见节点锚定，避免按旧像素偏移
    // 落到完全不同的节点。端口表头及组头吸顶，会遮挡列表顶部的一段空间。
    const boxes = root.matches('.table-wrap')?[root]:root.querySelectorAll('.members');
    const anchors = [];
    for (const box of boxes) {
      const inset = box===root?92:0;
      const {top,bottom} = box.getBoundingClientRect();
      const located = box.querySelector('.member-tile.located');
      const bounds = located?.getBoundingClientRect();
      // 刚点过「定位当前节点」时优先保证它仍可见，特别是最后一排仅有一项时。
      const keep = bounds && bounds.bottom>top+inset && bounds.top<bottom;
      if (!keep && !box.scrollTop) continue;
      const item = keep?located:[...box.querySelectorAll('[data-node],.member-tile')].find(el=>el.getBoundingClientRect().bottom>top+inset);
      if (item) anchors.push({box,item,offset:item.getBoundingClientRect().top-top,inset});
    }
    apply(root.dataset.layout==='cards'?'list':'cards');
    for (const {box,item,offset,inset} of anchors) {
      const rect = item.getBoundingClientRect();
      const y = Math.min(box.clientHeight-rect.height,Math.max(offset,inset));
      box.scrollTop += rect.top-box.getBoundingClientRect().top-y;
    }
    localStorage.setItem(key,root.dataset.layout);
  };
}
bindGroupLayout('systemLayout',$('groupList'),'cards');
bindGroupLayout('portLayout',$('portsTable').closest('.table-wrap'),'list');

let scope = "selected";
function setScope(next) {
  if (scope===next) return;
  scope=next;
  picked.clear();
  $("nodeSource").value="";
  $("searchNodes").value="";
  $("favoritesOnly").setAttribute("aria-pressed","false");
  renderNodes();
}
$("nodeTabs").onclick=event=>{if(event.target.dataset.scope)setScope(event.target.dataset.scope)};
$("nodeSource").onchange=()=>renderNodes();

// 折叠与勾选是两种独立状态。使用稳定的订阅 ID，重命名、同名订阅和后台刷新都不影响展开项。
// 筛选结果临时展开，清空条件后回到用户此前浏览的位置，不把一次搜索写入普通列表。
const sourceExpansion = new Map(), searchExpansion = new Map();
let expansion = sourceExpansion, lastFilter = "", nodeGroups = new Map();
let shownNodes = [];
// 表格隐藏列时同步扣减分组标题跨列数。否则 WebKit 仍会在右侧为两列
// 预留空白，节点名只剩一两个字。宽度切换只改表头，避免重建数百行。
const portBreakpoints=[matchMedia('(max-width:1190px)'),matchMedia('(max-width:1050px)')];
const sourceSpan=()=>7-portBreakpoints.filter(query=>query.matches).length;
for(const query of portBreakpoints)query.addEventListener('change',()=>{
  for(const cell of $('nodeRows').querySelectorAll('.node-group td[colspan]'))cell.colSpan=sourceSpan();
});
function groupedRows(sources, matches, criteria) {
  if (lastFilter !== criteria) {
    searchExpansion.clear();
    lastFilter = criteria;
    $("nodeRows").closest(".table-wrap").scrollTop = 0;
  }
  expansion = criteria ? searchExpansion : sourceExpansion;
  nodeGroups = new Map(sources.map(([key,name])=>[key,{name,nodes:[]}]));
  for (const node of matches) {
    const key = node.subscriptionId || "manual";
    if (!nodeGroups.has(key)) nodeGroups.set(key,{name:"未关联订阅",nodes:[]});
    nodeGroups.get(key).nodes.push(node);
  }
  for (const [key,group] of nodeGroups) if (!group.nodes.length) nodeGroups.delete(key);
  shownNodes = [];
  const sections = [];
  for (const [key,group] of nodeGroups) {
    const {name,nodes} = group;
    group.open = expansion.get(key) ?? (Boolean(criteria) || nodeGroups.size===1);
    const id = escapeHtml(key), title = escapeHtml(name), enabled = nodes.filter(n=>n.enabled).length;
    sections.push(`<tbody class="source-card"><tr class="node-group"><td><input type="checkbox" data-pick-group="${id}" aria-label="勾选 ${title} 的 ${nodes.length} 个节点" title="勾选本组符合筛选的 ${nodes.length} 个节点"></td>
      <td colspan="${sourceSpan()}"><button class="node-group-toggle" data-fold="${id}" aria-expanded="${group.open}">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m6 3 5 5-5 5"/></svg>
        <strong title="${title}">${title}</strong><span class="group-size">${nodes.length} 个节点</span>
        <span class="group-picked"></span><span>已启用 ${enabled}</span></button></td></tr>`);
    // 仅为展开项生成行，避免每次状态轮询都创建几百个不可见的开关。
    if (group.open) {
      for (const node of nodes) { shownNodes.push(node); sections.push(nodeRow(node,true)); }
    }
    sections.push("</tbody>");
  }
  const fold = $("foldNodes");
  fold.hidden = nodeGroups.size < 2;
  fold.textContent = shownNodes.length ? "全部收起" : "全部展开";
  return sections.join("");
}
function syncPicks() {
  // 已选页可勾选整个当前列表。全部节点页仅按订阅勾选，折叠不清除选择。
  function setCheck(box,nodes) {
    const count = nodes.reduce((sum,n)=>sum+Number(picked.has(n.id)),0);
    box.checked = count>0 && count===nodes.length;
    box.indeterminate = count>0 && count<nodes.length;
    box.disabled = !nodes.length;
    return count;
  }
  $("selectAll").hidden=scope!=="selected";
  if(scope==="selected")setCheck($("selectAll"),shownNodes);
  for (const box of $("nodeRows").querySelectorAll("[data-pick-group]")) {
    const count = setCheck(box,nodeGroups.get(box.dataset.pickGroup).nodes);
    box.closest("tr").querySelector(".group-picked").textContent=count?`勾选 ${count}`:"";
  }
  if(typeof updatePortCount==="function") updatePortCount();
  $("clearPicked").hidden = !picked.size;
  $("clearPicked").textContent = `清空勾选 (${picked.size})`;
}
function pickNodes(nodes,on) {
  for (const node of nodes) on ? picked.add(node.id) : picked.delete(node.id);
  for (const box of $("nodeRows").querySelectorAll(".node-select")) box.checked=picked.has(box.value);
  syncPicks();
}
$("nodeRows").addEventListener("change",({target})=>{
  if (target.dataset.pickGroup) pickNodes(nodeGroups.get(target.dataset.pickGroup).nodes,target.checked);
  if (target.matches(".node-select")) {
    target.checked ? picked.add(target.value) : picked.delete(target.value);
    syncPicks();
  }
});
$("nodeRows").addEventListener("click",event=>{
  // 卡片空白处仅切换批选。独立按钮和开关各自处理点击，避免收藏时分配端口。
  const card = event.target.closest('.grouped-table[data-layout=cards] [data-node]');
  if (card && !event.target.closest('button,input,label,a,[role=switch]') && !window.getSelection()?.toString()) {
    card.querySelector('.node-select').click();
    return;
  }
  const button = event.target.closest("[data-fold]");
  if (!button) return;
  const key = button.dataset.fold;
  const list = $("nodeRows").closest(".table-wrap");
  const open = nodeGroups.get(key).open;
  // 收起吸顶分组时，其下数百行会同时消失。将滚动位置锚定到该组头，防止跳进下一组中间。
  const offset = button.closest("td").getBoundingClientRect().top-list.getBoundingClientRect().top;
  expansion.set(key,!open);
  renderNodes();
  const next = [...$("nodeRows").querySelectorAll("[data-fold]")].find(b=>b.dataset.fold===key);
  if (next) list.scrollTop+=next.closest("tr").getBoundingClientRect().top-list.getBoundingClientRect().top-offset;
  next?.focus({preventScroll:true});
});
$("foldNodes").onclick=()=>{
  for (const key of nodeGroups.keys()) expansion.set(key,!shownNodes.length);
  renderNodes();
};
$("clearPicked").onclick=()=>{picked.clear();pickNodes([],false)};
$("selectAll").onchange=event=>{if(scope==="selected")pickNodes(shownNodes,event.target.checked);};
function hiddenPickNotice() {
  const hidden = picked.size - shownNodes.filter(n=>picked.has(n.id)).length;
  return hidden ? `其中 ${hidden} 个节点已折叠或被筛选隐藏。` : "";
}
function renderNodes() {
  const selected = scope === "selected";
  for(const button of $("nodeTabs").children){
    button.setAttribute("aria-pressed",String(button.dataset.scope===scope));
    button.textContent=button.dataset.scope==="selected"?`已选节点 · ${appState.nodes.filter(n=>n.enabled).length}`:`全部节点 · ${appState.nodes.length}`;
  }
  for (const id of ["deleteSelected","enableSelected"]) $(id).hidden=selected;
  $("portLayout").hidden=selected;
  $("testButton").hidden=!selected;
  $("disableSelected").hidden=!selected;
  const sources=sourceOptions();
  updateOptions($("nodeSource"),[["","全部来源"],...sources]);
  const filter=$("nodeSource").value;
  const query = ($("searchNodes")?.value || "").trim().toLowerCase();
  const favorites = $("favoritesOnly").getAttribute("aria-pressed") === "true";
  const sorted = [...appState.nodes].sort((a,b) => Number(!!b.favorite) - Number(!!a.favorite));
  const active=sorted.filter(node=>node.enabled);
  const pool=selected?active:sorted;
  const visible = pool.filter(node => (!filter || (node.subscriptionId || "manual")===filter) && (!favorites || node.favorite) && [node.name, node.server, node.protocol, node.localPort, appState.portInfo?.[node.localPort]?.note,...(appState.portInfo?.[node.localPort]?.tags||[])].join(" ").toLowerCase().includes(query));
  const eligible = new Set(pool.map(n=>n.id));
  for (const id of picked) if (!eligible.has(id)) picked.delete(id);
  const table = $("portsTable");
  table.closest(".table-wrap").classList.toggle("grouped-table",!selected);
  // 定时轮询常常拿到完全相同的节点。复用原 DOM，防止丢失键盘焦点或打断拖动。
  // 只有渲染结果变化才重建行。发生写入的行另外从进行中的请求表恢复禁用态。
  let markup;
  if (selected) {
    shownNodes = visible;
    $("foldNodes").hidden = true;
    markup = "<tbody>"+visible.map(node=>nodeRow(node,true)).join("")+"</tbody>";
  } else {
    const criteria = filter || query || favorites ? JSON.stringify([filter,query,favorites]) : "";
    markup = groupedRows(sources,visible,criteria);
  }
  if (markup !== lastNodeMarkup) {
    const focus = document.activeElement;
    const restore = focus.matches('.node-toggle') ? focus.closest('tr').dataset.node : null;
    // 每个来源拥有独立的 tbody，便于用同一圆角边框包住标题和展开内容。
    // 保留表头与外层事件委托，避免重绑已选页的全选控件和拖动监听器。
    for(const body of Array.from(table.tBodies))body.remove();
    if(markup)table.insertAdjacentHTML("beforeend",markup);
    lastNodeMarkup = markup;
    if (restore) nodeSwitch(restore)?.focus({preventScroll:true});
    for (const [id, enabled] of pendingNodes) {
      const field = nodeSwitch(id);
      if (field) { field.disabled = true; field.checked = enabled; }
    }
  }
  syncPicks();
  $("emptyNodes").textContent = visible.length ? "" : selected && !active.length ? "还没有固定端口。切换至「全部节点」选择线路。" : appState.nodes.length ? "没有匹配的节点" : "还没有节点，请前往订阅页导入。";
  $("nodesCount").textContent = selected ? `显示 ${visible.length} / ${pool.length} 个节点` :
    `${nodeGroups.size} 个来源 · ${visible.length} 个节点 · 已展开 ${shownNodes.length} 个`;
  const enabled = appState.nodes.filter((node) => node.enabled).length;
  $("enabledCount").textContent = `已启用 ${enabled} 个`;
  $("nodeCountNav").textContent = enabled;
  renderPorts(active);
  renderPortTools(selected,visible);
}

// 只注册一次事件。用节点 ID 回读当前行，避免请求期间切换筛选后把结果写到旧控件。
let lastNodeMarkup;
const pendingNodes = new Map();
const nodeSwitch = id => $("nodeRows").querySelector(`[data-node="${CSS.escape(id)}"] .node-toggle`);
$("nodeRows").addEventListener("change", async ({target}) => {
  if (!target.matches('.node-toggle')) return;
  const id = target.closest('tr').dataset.node;
  if (pendingNodes.has(id)) return;
  pendingNodes.set(id, target.checked);
  const hadFocus = document.activeElement === target;
  target.disabled = true;
  try {
    await api('/nodes/enabled', {method:'POST', body:{ids:[id], enabled:target.checked}});
    await refresh();
  } catch (error) {
    notify(error.message);
  } finally {
    pendingNodes.delete(id);
    const field = nodeSwitch(id);
    if (field) {
      field.disabled = false;
      field.checked = !!appState.nodes.find(n => n.id === id)?.enabled;
      if (hadFocus && document.activeElement === document.body) field.focus({preventScroll:true});
    }
  }
});

// 点击成功后才标记复制结果。提示使用原有 status 区，便于键盘与读屏用户获知结果。
document.querySelector('.main-area').addEventListener('click', async event => {
  const button = event.target.closest('[data-copy]');
  if (!button) return;
  try {
    await navigator.clipboard.writeText(button.dataset.copy);
    button.classList.add('copied');
    notify(button.closest('.quality-address')?'出口 IP 已复制':'代理地址已复制');
    setTimeout(() => button.classList.remove('copied'), 1200);
  } catch { notify(button.closest('.quality-address')?button.dataset.copy:`代理地址：${button.dataset.copy}`); }
});

// 耗时只反映本次请求已经等待的时间。订阅可能还要排队或下载外部集合，
// 后端不提供总字节数，所以不显示虚构的百分比。独立计时也不依赖状态轮询。
function subscriptionProgress(status, label) {
  const start = performance.now();
  status.dataset.state = "pending";
  status.replaceChildren(document.createTextNode(label + "… "));
  const elapsed = document.createElement("span");
  elapsed.setAttribute("aria-hidden", "true");
  status.append(elapsed);
  const tick = () => {
    const seconds = Math.floor((performance.now() - start) / 1000);
    elapsed.textContent = seconds + " 秒" + (seconds >= 10 ? " · 网络较慢或订阅包含外部资源，请稍候" : "");
  };
  tick();
  const timer = setInterval(tick, 1000);
  return (message = "", failed = false) => {
    clearInterval(timer);
    status.dataset.state = failed ? "error" : "done";
    status.textContent = message;
  };
}

// 订阅与共享操作共用应用内确认框。部分桌面 WebView 会直接取消 window.confirm。
const subConfirm = $("subscriptionConfirm");
function confirmInApp(title, details, action, danger=true) {
  $("confirmTitle").textContent = title;
  $("confirmDetails").textContent = details;
  $("confirmAction").textContent = action;
  $("confirmAction").classList.toggle("danger", danger);
  $("confirmAction").classList.toggle("button-primary", !danger);
  subConfirm.returnValue = "";
  subConfirm.showModal();
  return new Promise(resolve => {
    subConfirm.addEventListener("close", () => resolve(subConfirm.returnValue === "yes"), {once:true});
  });
}
$("confirmCancel").onclick = () => subConfirm.close();
$("confirmAction").onclick = () => subConfirm.close("yes");

// 只为当前订阅选择下载路线。加入下一条链接时恢复直连，防止沿用上一条的代理选择。
// 旧版本没有该字段，展示原有的“跟随系统”行为，由用户决定何时切换。
const downloadRoutes = {
  direct: ["直连", "不使用系统或环境代理，适合首次安装或仅限直连的链接。TUN 和 VPN 仍可能接管流量。"],
  proxy: ["仅用代理", "使用系统或环境中的 HTTP(S) 代理。没有匹配的代理时停止下载，不会改用直连。"],
  system: ["跟随系统", "按当前系统和环境设置下载。未配置代理或命中代理例外时会直连。"],
};
function subscriptionRouteLabel(sub) {
  return downloadRoutes[sub.downloadRoute || "system"][0];
}
function syncRouteHint(field, hint) {
  hint.textContent = downloadRoutes[field.value][1];
}
for (const [field, hint] of [[$("subscriptionRoute"), $("routeHint")]]) {
  for (const [value, [title]] of Object.entries(downloadRoutes)) field.add(new Option(title, value));
  field.addEventListener("change", () => syncRouteHint(field, hint));
  syncRouteHint(field, hint);
}

// 请求状态与卡片的生命周期分开。即使轮询更新配额，仍能找到正确的进度和禁用态。
const subscriptionTasks = new Map();
// 命中区域绑定在按钮，矢量路径只用于绘制。按钮的名称、工具提示与任务进度
// 一起变化，避免翻译或轮询把图标替换成不同宽度的文字。
const subscriptionTools = {
  edit: ["编辑","M13 5H5a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8M16 4l4 4M9 15l1-4 8-8a2.8 2.8 0 0 1 4 4l-8 8-5 1z"],
  refresh: ["刷新","M20 4v6h-6M20 10a8 8 0 1 0-1 7"],
  delete: ["删除","M3 6h18M9 6V3h6v3M5 6l1 14a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1l1-14M10 10v7m4-7v7"],
};
function subscriptionActions(id) {
  return Object.entries(subscriptionTools).map(([action,[label,path]])=>
    `<button class="icon-action${action==='delete'?' danger':''}" data-sub-action="${action}" data-sub-id="${escapeHtml(id)}" title="${label}" aria-label="${label}"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="${path}"/></svg></button>`).join('');
}
function syncSubscriptionTasks() {
  for (const card of $("subscriptionCards").children) {
    const task = subscriptionTasks.get(card.querySelector("[data-sub-id]").dataset.subId);
    for (const button of card.querySelectorAll("[data-sub-action]")) {
      button.disabled = !!task?.pending;
      const action = button.dataset.subAction;
      const active = !!task?.pending && task.action === action;
      const label = subscriptionTools[action][0] + (active ? "中…" : "");
      if (button.dataset.caption !== label) {
        button.dataset.caption = label;
        button.title = label;
        button.setAttribute("aria-label",label);
        button.setAttribute("aria-busy",String(active));
      }
    }
    if (task && !card.contains(task.status)) card.querySelector(".subscription-details").append(task.status);
  }
}

$("subscriptionCards").addEventListener("click", async event => {
  const button = event.target.closest("[data-sub-action]");
  if (!button) return;
  const {subId:id, subAction:action} = button.dataset;
  const sub = appState.subscriptions.find(s => s.id === id);
  if (!sub || subscriptionTasks.get(id)?.pending) return;
  if (action === "edit") return editSubscription(sub);
  const deleting = action === "delete";
  if (deleting) {
    // 不自动中断现有连接。提前给出可操作的入口，服务端仍会在提交时再次检查。
    if (appState.catalog?.source === id && appState.catalog.mode !== "direct" && hasSystem()) {
      if (await confirmInApp("订阅正在使用", `系统代理、局域网代理或 TUN 正在使用「${sub.name}」。请先切换订阅来源，或关闭相关入口，再返回删除。`, "前往系统代理", false)) {
        navigate("system");
        $("systemSource").focus();
      }
      return;
    }
    const nodes = appState.nodes.filter(n => n.subscriptionId === id);
    const ports = nodes.filter(n => n.localPort).length;
    if (!await confirmInApp("删除订阅？", `将删除「${sub.name}」及其 ${nodes.length} 个节点，释放 ${ports} 个固定端口。此操作无法撤销。`, "确认删除")) return;
  } else if (sub.localFile && !await confirmInApp("覆盖本地文件？", "刷新将覆盖手动修改的文件，单独编辑的规则和代理组会保留。", "继续刷新")) return;

  const status = subscriptionTasks.get(id)?.status || document.createElement("div");
  status.className = "subscription-status";
  status.setAttribute("role", "status");
  const task = {action, status, pending:true};
  subscriptionTasks.set(id, task);
  syncSubscriptionTasks();
  const finish = subscriptionProgress(status, deleting ? "正在删除订阅" : sub.local ? "正在更新本地配置" : `正在下载并更新订阅 · ${subscriptionRouteLabel(sub)}`);
  try {
    const result = deleting
      ? await api("/subscriptions/delete", {method:"POST", body:{id}})
      : await reviewSubscription({id, discardFile:!!sub.localFile});
    if (result.cancelled) return finish("已取消更新");
    const warning = result.protected ? result.protected+" 个端口已保护，请到多端口代理重新绑定" : result.stale
      ? `${result.stale} 个集合更新失败，已使用缓存` : "";
    finish(warning, !!warning);
    const message = deleting ? "订阅及其节点已删除" : geoHint(result) || warning;
    if (message) notify(message);
    await refresh();
  } catch (error) {
    finish(error.message, true);
    notify(error.message);
  } finally {
    task.pending = false;
    // 成功时间已在卡片中展示。移除任务引用，避免轮询重建卡片时把旧提示再挂回去。
    if (status.dataset.state === "done") {
      status.remove();
      subscriptionTasks.delete(id);
    }
    syncSubscriptionTasks();
  }
});

// 提示跟随当前缓存状态。用户补齐地理库后无需刷新订阅，下一次状态回读即可清除。
function geoHint(item) {
  return item.missingGeo?.length
    ? `固定端口和全局模式可用。使用规则模式前，请到「资源与检查」下载 ${item.missingGeo.join("、")}。`
    : "";
}

let lastSubscriptionMarkup = "";
function renderSubscriptions() {
  const target = $("subscriptionCards");
  const markup = appState.subscriptions.map((subscription) => {
    const count = appState.nodes.filter((node) => node.subscriptionId === subscription.id).length;
    const url = escapeHtml(subscription.host || "本地订阅");
    return `<article class="subscription-card">${qrSubscriptionIcon(subscription)}<div class="subscription-details"><b>${escapeHtml(subscription.name)} <span class="node-meta">· ${count} 个节点</span></b><small title="${url}">${url} · 更新于 ${formatDate(subscription.updatedAt,true)} · ${subscription.groupCount || 0} 个代理组${subscription.rollbackHold?' · 已回滚，自动更新已暂停':subscription.localFile?' · 已修改本地文件':''}</small>${geoHint(subscription) ? `<small class="delay-bad">${escapeHtml(geoHint(subscription))}</small>` : ""}</div><div class="subscription-actions icon-tools">${subscriptionActions(subscription.id)}</div>${quotaCard(subscription)}</article>`;
  }).join("");
  if (markup !== lastSubscriptionMarkup) {
    target.innerHTML = markup;
    lastSubscriptionMarkup = markup;
    for (const id of subscriptionTasks.keys()) {
      if (!appState.subscriptions.some(sub => sub.id === id)) subscriptionTasks.delete(id);
    }
  }
  syncSubscriptionTasks();
  $("emptySubscriptions").textContent = appState.subscriptions.length ? "" : "尚未添加订阅。";
  $("subscriptionCountNav").textContent = appState.subscriptions.length;
}

// 通过短效令牌确认后端保留的同一份候选，确认时不再提交网址、原文或凭据。
// 该入口也供主文件、集合与回滚调用，避免某个刷新按钮绕过端口影响检查。
async function reviewSubscription(body) {
  if (!window.reviewProfile) throw Error("编辑器尚未就绪，请重新打开窗口");
  const preview = await api("/subscriptions/refresh", {method: "POST", body:{...body, preview:true}});
  if (!preview.token) {
    // 兼容仍返回已完成结果的旧服务。此时绝不能重发刷新请求。
    if (typeof preview.updated === "number" || preview.saved === true) return preview;
    throw Error("未取得订阅预览，请重试");
  }
  const apply = await window.reviewProfile(preview);
  return api("/subscriptions/review", {
    method: "POST", body:{id:body.id, token:preview.token, action:apply ? "apply" : "cancel"}
  });
}

// React 编辑器只接收本次选中的订阅，读写仍走带窗口令牌的同一 API。
// 关闭后再轮询，避免提交期间卡片重建使当前草稿切换到其他订阅。
function editSubscription(sub) {
  if (!window.openProfileEditor) return notify("编辑器尚未就绪，请重新打开窗口");
  window.openProfileEditor(sub, {
    post: (action, body, signal) => action === "refresh" && (!body.edit || body.edit.section === "file")
      ? reviewSubscription(body)
      : api("/subscriptions/" + action, {method:"POST", body, signal}),
    progress: subscriptionProgress,
    saved: async result => {
      await refresh();
      notify(result.protected ? result.protected+" 个端口已保护，请到多端口代理重新绑定" : geoHint(result) || "订阅已保存");
    }
  });
}

// 状态文字与开关都从后端回读，避免授权取消或托盘操作时界面先行显示成功。
let portsBusy = false;
function syncPortsSwitch() {
  syncDashboardSwitches();
  const button = $("serviceButton"), on = appState.running;
  const count = appState.nodes.filter(n=>n.listening).length;
  button.disabled = portsBusy;
  button.setAttribute('aria-checked',String(on));
  button.title = on ? '停止多端口代理' : '启动多端口代理';
  syncRestartButtons();
  const h=appState.portsHealth;
  const warning=on && h?.warning;
  const missing=appState.nodes.filter(n=>n.needsImport).length;
  const failed=appState.nodes.filter(n=>{
    const event=h?.events?.[n.localPort];
    return n.enabled && event && !event.ok && event.age<60;
  }).length;
  const alert=warning || (on && failed && failed+' 个固定端口最近拨号失败，请检查对应上游') ||
    (missing && missing+' 个旧节点缺少代理参数，请刷新订阅或重新导入');
  $("portsAlert").hidden=!alert;
  $("portsAlertText").textContent=alert || '';
  // 等待采样和历史恢复都不占单独一行。故障走上方告警，最近恢复可从汇总悬停查看。
  $("portSummary").title=on && h?.lastRecovery || "";
  $("serviceBadge").textContent = portsBusy ? '切换中…' : warning ? '需检查' : on ? `已开启 · ${count} 个` : '已关闭';
}
function renderState() {
  syncPortsSwitch();
  refreshLan();
  $("sideVersion").textContent = appState.version || "";
  renderWorkspace();
  if (!$("subscriptionTools").hidden && $("view-subscriptions").classList.contains("active")) renderResources();
  syncTun();
  systemCommands();
  syncRestorePreference();
  syncClosePreference();
  syncPersonalization();
  if (appState.hasImport) void window.psOfferImport?.();
  if (!settingsDirty) {
    loadAdvanced();
    fillTunOptions(appState.settings.network?.tun);
    $("dns").value=appState.settings.network?.dns||"";
    networkFields.forEach(k=>$(k).checked=appState.settings.network?.[k] ?? (k==="wakeRestart"));
    $("refreshMinutes").value = String(appState.settings.refreshMinutes || 0);
    $("testMinutes").value = String(appState.settings.testMinutes || 0);
    $("systemPort").value = appState.settings.systemPort || 7890;
    $("basePort").value = appState.settings.basePort || 20001;
    $("allowLan").checked = Boolean(appState.settings.allowLan);
    $("settingsForm").classList.remove("dirty");
    document.dispatchEvent(new Event("portshunt:settings"));
    // 后端配置是最终来源，本地缓存只负责首次绘制时避免主题闪烁。
    if (!$("toggleTheme").disabled) applyTheme(appState.settings.theme || "system");
  }
  const cores = appState.cores?.cores || [];
  const coreVersion = (name) => cores.find((core) => core.name === name)?.version || "已内置";
  $("mihomoVersion").textContent = coreVersion("mihomo");
  $("currentVersion").textContent = appState.version || "—";
  renderNodes();
  renderSubscriptions();
  renderSystemProxy();
  syncPlatform();
}

let refreshSequence = 0;
async function refresh() {
  const sequence = ++refreshSequence;
  try {
    const next = await api("/state");
    if (sequence !== refreshSequence) return;
    appState = next;
    renderState();
    return true;
  }
  catch (error) { notify(error.message); }
}

$("serviceButton").addEventListener("click", async () => {
  if (portsBusy) return;
  const stop = appState.running;
  if (!stop && !appState.nodes.some(n=>n.enabled) && !Object.values(appState.portInfo||{}).some(m=>m.missing)) {
    setScope('all'); navigate('nodes'); return notify('请先选择要启动的节点');
  }
  portsBusy = true; syncPortsSwitch();
  try {
    await api(stop ? "/stop" : "/start", { method: "POST", body: {} });
    notify(stop ? "多端口代理已停止" : "多端口代理已启动");
  } catch (error) { notify(error.message); }
  finally { await refresh(); portsBusy = false; syncPortsSwitch(); }
});

// 此表单同样接收协议唤起与二维码草稿。确认前不写入，也不会自动分配端口。
const nodeImportTip=$("nodeImportHint").textContent;
$("openNodeImport").onclick=()=>{
  $("nodeImportHint").textContent=nodeImportTip;
  $("nodeImport").showModal();
};
$("closeNodeImport").onclick=()=>$("nodeImport").close();
$("importButton").addEventListener("click", async () => {
  const links = $("importLinks").value.trim();
  if (!links) { $("nodeImportHint").textContent="请先粘贴节点链接或 Clash 配置"; return; }
  $("importButton").disabled=$("importLinks").disabled=true;
  try {
    const result = await api("/import", { method: "POST", body: { links } });
    $("importLinks").value = "";
    $("nodeImport").close();
    notify(`已导入 ${result.imported} 个节点`);
    await refresh();
  } catch (error) { $("nodeImportHint").textContent=error.message; }
  finally { $("importButton").disabled=$("importLinks").disabled=false; }
});

async function setSelected(enabled) {
  const ids = [...picked];
  if (!ids.length) return notify("请先选择节点");
  const notice = hiddenPickNotice();
  if (notice && !confirm(`确定为 ${ids.length} 个节点${enabled ? "分配" : "释放"}端口？${notice}`)) return;
  try { await api("/nodes/enabled", { method: "POST", body: { ids, enabled } }); picked.clear(); await refresh(); notify(enabled ? "已为所选节点分配端口" : "已释放所选端口"); }
  catch (error) { notify(error.message); }
}
$("enableSelected").addEventListener("click", () => setSelected(true));
$("disableSelected").addEventListener("click", () => setSelected(false));
$("deleteSelected").addEventListener("click", async () => {
  const ids = [...picked];
  if (!ids.length) return notify("请先选择节点");
  if (!confirm(`确定从节点库删除 ${ids.length} 个节点？${hiddenPickNotice()}仅释放端口请在已选节点中移出。`)) return;
  try { await api("/nodes/delete", { method: "POST", body: { ids } }); picked.clear(); await refresh(); notify("所选节点已删除"); }
  catch (error) { notify(error.message); }
});
$("searchNodes").addEventListener("input", () => renderNodes());

async function testFixedPorts() {
  const original=new Map(appState.nodes.filter(n=>n.listening).map(n=>[n.id,routeIdentity(n)]));
  const results=[];
  let end;
  await readTestResults('/test',{},row=>{
    if (row.done) {end=row;return;}
    // 兼容返回整批 JSON 的旧后端。每个流式样本只更新自己的延迟格，避免几百个
    // 端口反复重建整张表；换绑或停用的端口只接受结束时重新读取到的状态。
    if (Array.isArray(row.results)) {results.push(...row.results);end={count:results.length};return;}
    results.push(row);
    const node=appState.nodes.find(n=>n.id===row.id && n.localPort===row.port && n.listening);
    if (!node || routeIdentity(node)!==original.get(row.id)) return;
    node.delayMs=row.delayMs;
    node.firstDelayMs=row.firstDelayMs;
    const cell=$("nodeRows").querySelector(`tr[data-node="${CSS.escape(node.id)}"] td:last-child`);
    if (cell) {
      cell.outerHTML=portDelay(node);
      lastNodeMarkup=null;
    }
  });
  if (end?.error) throw Error(end.error);
  if (end?.count!==results.length) throw Error("测速任务中断");
  return {results};
}

$("testButton").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  button.disabled = true;
  button.setAttribute("aria-busy","true");
  syncDashboardSwitches();
  try {
    const result = await testFixedPorts();
    const failed = result.results.filter((item) => !item.success).length;
    const firstFailure = result.results.find((item) => !item.success);
    const summary = `连接测试完成，成功 ${result.results.length - failed} 个，失败 ${failed} 个`;
    await refresh();
    const expired=result.results.filter(item=>{
      const node=appState.nodes.find(n=>n.id===item.id);
      return !item.success && node && node.delayMs<0 && expiredExit(node);
    }).length;
    const detail=expired ? `${expired} 个出口的订阅已到期，请刷新订阅或更换节点` : firstFailure?.error;
    notify(detail ? `${summary}。${detail}` : summary);
  } catch (error) { notify(error.message); void refresh(); }
  finally { button.disabled = false; button.removeAttribute("aria-busy"); syncDashboardSwitches(); }
});

$("addSubscription").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  const url = $("subscriptionUrl").value.trim();
  if (!url) return notify("请填写订阅链接");
  const name = $("subscriptionName").value.trim();
  const downloadRoute = $("subscriptionRoute").value;
  const finish = subscriptionProgress($("importStatus"), `正在下载并导入订阅 · ${subscriptionRouteLabel({downloadRoute})}`);
  button.disabled = $("subscriptionName").disabled = $("subscriptionUrl").disabled = $("subscriptionRoute").disabled = $("openLocalFiles").disabled = $("localLoad").disabled = true;
  button.textContent = "导入中…";
  try {
    const result = await api("/subscriptions/add", { method: "POST", body: { name, url, downloadRoute } });
    $("subscriptionName").value = $("subscriptionUrl").value = "";
    $("subscriptionRoute").value = "direct";
    syncRouteHint($("subscriptionRoute"), $("routeHint"));
    const message = `已添加订阅，导入 ${result.imported} 个候选节点`;
    finish(message);
    notify(geoHint(result) || message);
    await refresh();
  } catch (error) {
    finish(error.message, true);
    notify(error.message);
  } finally {
    button.disabled = $("subscriptionName").disabled = $("subscriptionUrl").disabled = $("subscriptionRoute").disabled = $("openLocalFiles").disabled = $("localLoad").disabled = false;
    button.textContent = "导入订阅";
  }
});

// 单独生效的开关不计入表单草稿。其余应用偏好需要防止五秒轮询覆盖。
const settingsForm = $("settingsForm");
let settingsRevision = 0;
let noticeTimer;
const saveButton = $("saveSettings");
let savingPreferences = false;
let queuedPreferences = null;

// 只锁住已提交的那一版。若用户继续编辑，新草稿可以再次点击保存。
// 原生按钮和增强按钮共享这一个状态，避免显示“有未保存的修改”却无法操作。
function showSaveState(pending) {
  saveButton.disabled = pending;
  saveButton.textContent = pending ? "保存中…" : "保存设置";
  $("settingsNotice").textContent = pending ? "" : settingsDirty ? "有未保存的修改" : "设置已保存";
}
function markPreferencesDirty(event) {
  if (event.target.closest(".optics") || event.target === $("displayLanguage") || event.target === $("autoStart") || event.target === $("autoExit") || event.target === closeToggle || event.target === restoreToggle) return;
  clearTimeout(noticeTimer);
  settingsRevision++;
  settingsDirty = true;
  settingsForm.classList.add("dirty");
  showSaveState(false);
}
settingsForm.addEventListener("input", markPreferencesDirty);
settingsForm.addEventListener("change", markPreferencesDirty);
$("themeMode").addEventListener("change", (event) => applyTheme(event.target.value));
document.querySelectorAll("[data-pick-theme]").forEach((button) => button.addEventListener("click", () => {
  $("themeMode").value = button.dataset.pickTheme;
  $("themeMode").dispatchEvent(new Event("change", { bubbles: true }));
}));

// 侧栏折叠只改变窗口布局，保留导航按钮、所有业务状态以及页面上的编辑内容。
const menu = document.querySelector(".nav-list");
const menuItems = [...menu.querySelectorAll(".nav-item")];
const menuMark = document.createElement("span");
menuMark.setAttribute("aria-hidden", "true");
menuMark.className = "rail-glass";
menu.append(menuMark);
// 只测量布局坐标，导航滚动不会改变相对偏移。缩放、折叠和切换语言时直接校准
// 尺寸，动画只改变位置。快速连点由 CSS 从当前帧接续，不排队播放旧页面。
function positionMenuMark(animate) {
  const item = menu.querySelector(".nav-item.active");
  if (!item) return;
  const {offsetWidth,offsetHeight,offsetTop,offsetLeft} = item;
  menuMark.classList.toggle("ready", animate);
  Object.assign(menuMark.style, {
    width:offsetWidth+"px", height:offsetHeight+"px",
    transform:`translate3d(${offsetLeft}px,${offsetTop}px,0)`
  });
}
const menuObserver = new ResizeObserver(() => positionMenuMark(false));
menuObserver.observe(menu);
for (const item of menuItems) menuObserver.observe(item);
for (const item of menuItems) {
  // 数字角标随轮询变化，名称只读原文字。图标模式仍可用鼠标提示和读屏查找入口。
  item.title = [...item.childNodes].find(node => node.nodeType === Node.TEXT_NODE && node.textContent.trim()).textContent.trim();
  item.id = "nav-" + item.dataset.view;
  const panel = $("view-" + item.dataset.view);
  item.setAttribute("role", "tab");
  item.setAttribute("aria-controls", panel.id);
  panel.setAttribute("role", "tabpanel");
  panel.setAttribute("aria-labelledby", item.id);
}
function selectNavigation(view) {
  // 只移动一片选中底色。鼠标、快捷入口、方向键和无 WebGL 的界面都从同一个
  // 当前页读取状态，动画完成与否不会影响业务操作或窗口焦点。
  for (const item of menuItems) {
    const selected = item.dataset.view === view;
    item.classList.toggle("active", selected);
    item.tabIndex = selected ? 0 : -1;
    item.setAttribute("aria-selected", String(selected));
    if (selected) {
      item.setAttribute("aria-current", "page");
      $("viewName").textContent = item.title;
    } else item.removeAttribute("aria-current");
  }
  positionMenuMark(!!menuMark.style.transform);
}
selectNavigation(menu.querySelector(".active").dataset.view);
const wideMenu = matchMedia("(min-width:821px)");
function orientMenu() {
  menu.setAttribute("aria-orientation", wideMenu.matches ? "vertical" : "horizontal");
}
orientMenu();
wideMenu.addEventListener?.("change", orientMenu);
menu.addEventListener("keydown", event => {
  if (event.altKey || event.metaKey || event.ctrlKey) return;
  const index = menuItems.indexOf(event.target);
  if (index < 0) return;
  const step = wideMenu.matches ? {ArrowUp:-1, ArrowDown:1} : {ArrowLeft:-1, ArrowRight:1};
  const next = event.key === "Home" ? 0 : event.key === "End" ? menuItems.length - 1
    : (index + step[event.key] + menuItems.length) % menuItems.length;
  if (!menuItems[next]) return;
  event.preventDefault();
  menuItems[next].focus();
  menuItems[next].click();
});
function setRailCollapsed(collapsed) {
  document.documentElement.classList.toggle("rail-collapsed",collapsed);
  $("toggleRail").setAttribute("aria-expanded", String(!collapsed));
  $("toggleRail").title = collapsed ? "展开侧栏" : "收起侧栏";
  $("toggleRail").setAttribute("aria-label",$("toggleRail").title);
}
setRailCollapsed(localStorage.getItem("portshunt-rail")==="collapsed");
$("toggleRail").onclick = () => {
  const collapsed = $("toggleRail").getAttribute("aria-expanded")==="true";
  setRailCollapsed(collapsed);
  localStorage.setItem("portshunt-rail",collapsed?"collapsed":"open");
};
$("toggleTheme").onclick = async () => {
  const previous = document.documentElement.dataset.themeMode;
  const next = ["black","pure-black"].includes(document.documentElement.dataset.theme)?"white":"black";
  // 有草稿时跟随原来的手动保存流程，避免全量表单和快捷切换并发写入。
  if (settingsDirty || savingPreferences) {
    document.querySelector('[data-pick-theme="'+next+'"]').click();
    notify("外观已预览，请在应用设置中保存修改");
    return;
  }
  $("toggleTheme").disabled = true;
  applyTheme(next);
  try {
    await api("/settings/theme",{method:"POST",body:next,signal:AbortSignal.timeout(10000)});
    appState.settings.theme = next;
  } catch (error) {
    if (!settingsDirty) applyTheme(previous);
    notify(error.message);
  } finally {
    $("toggleTheme").disabled = false;
    void refresh();
  }
};

settingsForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (saveButton.disabled || lanSaving) return;
  clearTimeout(noticeTimer);
  // 在禁用按钮前读取完整表单。快照只包含偏好，避免把旧的规则编辑结果一起发回。
  const settings = {
    appearance:readLook(),
    network: {
      tun: readTunOptions(),
      dnsPolicy:$("dnsPolicy").value.trim(),fakeFilter:$("fakeFilter").value.trim(),bypass:$("bypass").value.trim(),
      dns: $("dns").value.trim(),
      ...Object.fromEntries(networkFields.map(key => [key, $(key).checked])),
    },
    refreshMinutes: Number($("refreshMinutes").value),
    testMinutes: Number($("testMinutes").value),
    allowLan: $("allowLan").checked,
    systemPort: Number($("systemPort").value),
    basePort: Number($("basePort").value),
    theme: $("themeMode").value,
  };
  queuedPreferences = {revision: settingsRevision, settings};
  showSaveState(true);
  if (savingPreferences) return;
  savingPreferences = true;
  syncDashboardSwitches();
  try {
    // 只排队明确点击过保存的最新快照。请求串行，防止慢响应把新值覆盖成旧值。
    while (queuedPreferences) {
      const {revision, settings} = queuedPreferences;
      queuedPreferences = null;
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 20000);
      try {
        await api("/settings", {method:"POST", body:settings, signal:controller.signal});
        if (revision === settingsRevision) {
          settingsDirty = false;
          settingsForm.classList.remove("dirty");
          noticeTimer = setTimeout(() => { $("settingsNotice").textContent = ""; }, 2200);
          if (!$("view-settings").classList.contains("active")) notify("设置已保存");
        }
      } catch (error) {
        // 校验错误或本地服务无响应都保留草稿。超时不能证明后端没有写入。
        settingsDirty = true;
        settingsForm.classList.add("dirty");
        if (!queuedPreferences) notify(controller.signal.aborted ? "保存超时，请核对设置或重试" : error.message);
      } finally {
        clearTimeout(timeout);
      }
    }
  } finally {
    savingPreferences = false;
    syncDashboardSwitches();
    showSaveState(false);
    // /state 还会读取系统代理和端口，慢查询不应延长保存按钮的禁用时间。
    void refresh();
  }
});

// 只在验签完成后弹窗。稍后可从设置重新打开，不重复下载已缓存的版本。
(() => {
  const toggle=$('autoUpdate'), check=$('checkUpdate'), dialog=$('updateDialog'), result=$('updateResult');
  const post=(path,body,signal)=>api('/update/'+path,{method:'POST',body,signal});
  let current, active, scheduled, pendingPrompt=false, installing=false;
  function updateError(error){
    // WebKit 对中断的回环请求只报告 Load failed。保留后端可操作的下载 / 验签错误，
    // 仅在根本没收到响应时提示本机连接中断，避免误导用户去调整 GitHub 代理。
    result.dataset.state='error';
    result.textContent=error instanceof TypeError ? '与本机更新服务的连接中断，请重新检查更新' : error.message;
  }
  function promptInstall(){
    if(!pendingPrompt || !current || installing || dialog.open || document.hidden || document.querySelector('dialog[open]'))return;
    $('newVersion').textContent='安装 PortShunt '+current.version+'？';
    $('updateNotice').textContent='已下载并验证签名 · '+bytes(current.size);
    dialog.showModal();
    pendingPrompt=false;
  }
  async function prepare(manual=false){
    if(active||installing||(!manual&&(!toggle.checked||toggle.disabled)))return;
    if(current){if(manual){pendingPrompt=true;promptInstall();}return;}
    const run=active={manual, controller:new AbortController()};
    check.disabled=true;
    delete result.dataset.state;
    result.textContent='正在检查并准备更新…';
    try{
      const info=await post('prepare',{manual},run.controller.signal);
      if(run!==active || (!manual&&!toggle.checked))return;
      if(info?.disabled){result.textContent='自动更新已关闭';return;}
      if(info?.available===false){result.textContent='当前已是最新版本';return;}
      // 空响应既不能表示已经是最新版，也不能触发安装询问。
      if(info?.available!==true || !info.version || !info.ticket || !(info.size>0))throw Error('更新服务返回的数据不完整，请重试');
      current=info;
      pendingPrompt=true;
      check.textContent='安装更新';
      result.textContent='版本 '+info.version+' 已就绪';
      promptInstall();
    }catch(e){if(run===active)updateError(e);}
    finally{if(run===active){active=null;check.disabled=false;}}
  }
  check.onclick=()=>prepare(true);
  $('postpone').onclick=()=>dialog.close();
  dialog.oncancel=e=>{if(installing)e.preventDefault();};
  // 不抢占已有表单；关闭表单或重新显示窗口时，只处理尚未展示的安装请求。
  document.addEventListener('close',e=>{if(e.target!==dialog)promptInstall();},true);
  document.addEventListener('visibilitychange',promptInstall);
  $('installNow').onclick=async()=>{
    if(!current||installing)return;
    installing=true;
    $('installNow').disabled=$('postpone').disabled=true;
    $('updateNotice').textContent='正在安装…';
    try{await post('install',{ticket:current.ticket,version:current.version});}
    catch(e){result.textContent='安装失败：'+e.message;dialog.close();current=null;check.textContent='检查更新';}
    finally{installing=false;$('installNow').disabled=$('postpone').disabled=false;}
  };
  async function preference(enabled){
    toggle.disabled=true;
    try{
      const saved=await post('preference',{enabled});
      toggle.checked=saved.enabled===true;
      // 关掉自动检查只取消自动任务，手动点下的检查仍应走完并保留验签结果。
      if(!toggle.checked && !active?.manual){
        pendingPrompt=false;
        active?.controller.abort();
        active=null;
        check.disabled=false;
        if(!current){delete result.dataset.state;result.textContent='自动更新已关闭';}
      }
    }catch(e){toggle.checked=enabled===false;updateError(e);}
    finally{toggle.disabled=false;}
    clearTimeout(scheduled);
    if(toggle.checked){
      if(!current && !active && !result.dataset.state)result.textContent='';
      scheduled=setTimeout(()=>prepare(),5000);
    }
  }
  toggle.onchange=()=>preference(toggle.checked);
  preference();
  setInterval(()=>prepare(),6*3600000);
})();

// 弹窗独立于轮询更新的表格，不会因为界面刷新而丢失尚未保存的输入。
function openEditor(id) {
  const node = appState.nodes.find(n => n.id === id);
  if (!node) return notify("节点已变化，请重新选择");
  const manual = node && !node.subscriptionId;
  const form = $("editForm");
  form.dataset.id = id;
  $("editTitle").textContent = manual ? "编辑节点" : "修改固定端口";
  $("editHint").textContent = "修改固定端口后，请同步更新对应应用的代理地址。";
  $("editError").textContent = "";
  const field = (key, show, value = "") => {
    const input = $(key);
    input.value = show ? value : "";
    input.disabled = input.parentElement.hidden = !show;
  };

  field("editName", manual, node?.name);
  field("editHost", manual, node?.server);
  field("editRemote", manual, node?.remotePort);
  field("editPort", node?.enabled, node?.localPort);
  $("editDialog").showModal();
  form.querySelector("input:enabled").select();
}
$("nodeRows").addEventListener("click", e => {
  if (e.target.dataset.editNode) openEditor(e.target.dataset.editNode);
});
$("editCancel").onclick = () => $("editDialog").close();
$("editForm").onsubmit = async event => {
  event.preventDefault();
  const body = {id:event.target.dataset.id};
  if (!$("editPort").disabled) body.localPort = Number($("editPort").value);
  if (!$("editName").disabled) Object.assign(body, {name: $("editName").value.trim(), server: $("editHost").value.trim(), remotePort: Number($("editRemote").value)});
  $("editSave").disabled = true;
  try {
    await api("/nodes/edit", {method: "POST", body});
    $("editDialog").close();
    await refresh();
    notify("节点设置已保存");
  } catch (error) { $("editError").textContent = error.message; }
  finally { $("editSave").disabled = false; }
};

let logLines = [], readingLogs = false, logsPaused=false, logEpoch=0;
$("pauseLogs").onclick=()=>{
  logsPaused=!logsPaused; logEpoch++;
  $("pauseLogs").textContent=logsPaused?"继续":"暂停";
  $("pauseLogs").setAttribute("aria-pressed",String(logsPaused));
  if(!logsPaused)refreshLogs();
};
$("clearLogs").onclick=async()=>{
  // 清空后丢弃在途旧响应，避免已清除的记录再次出现。
  try{await api("/logs/clear",{method:"POST",body:{}}); logEpoch++;logLines=[];drawLogs();}
  catch(error){notify(error.message);}
};
function drawLogs() {
  const kind = $("logType").value;
  const query = $("logFilter").value.trim().toLowerCase();
  const visible = logLines.filter(line => {
    const text = line.toLowerCase();
    return text.includes(query) && (kind === "error" ? /error|warn|fatal|失败|异常|错误|警告/.test(text) : text.includes(kind));
  });
  $("logCount").textContent = `${visible.length} / ${logLines.length} 条`;
  const panel = $("logOutput");
  // 仅把内核多地址拨号的换行还原成缩进行，避免日志里出现长串字面量反斜杠。
  // 真正的日志保持原样，空状态提示仍随界面语言切换。
  panel.translate = !visible.length;
  const content = visible.reverse().map(line=>line.replace(/\\n(?=dial tcp )/g,"\n          ")).join("\n") || (logLines.length ? "未找到匹配日志" : "暂无运行日志");
  if (panel.textContent !== content) panel.textContent = content;
}
async function refreshLogs(event) {
  if (readingLogs || (logsPaused && event?.currentTarget!==$("refreshLogs"))) return;
  const epoch=logEpoch;
  readingLogs = true;
  try { const rows = (await api("/logs")).logs || []; if(epoch===logEpoch){logLines=rows;drawLogs();} }
  catch (error) { notify(error.message); }
  finally { readingLogs = false; }
}
$("logType").onchange = $("logFilter").oninput = drawLogs;
$("refreshLogs").addEventListener("click", refreshLogs);
document.querySelector('[data-view="logs"]').addEventListener("click", refreshLogs);
setInterval(() => {
  if (!document.hidden && !logsPaused && $("view-logs").classList.contains("active")) refreshLogs();
}, 2000);

// 安装和移除是独立的系统操作，按钮不提交偏好设置，也不随定时刷新重试授权。
let serviceBusy=false;
async function networkService(action="status") {
  if (appState.platform!=="macos" || serviceBusy) return;
  const panel=$("networkService"), install=$("installService"), remove=$("removeService");
  panel.hidden=false;
  serviceBusy=true;
  install.disabled=remove.disabled=true;
  try {
    const {installed,ready}=await api("/network-service",{method:"POST",body:{action}});
    $("serviceState").textContent=ready?"服务已就绪":installed?"服务需要修复":"尚未安装";
    $("serviceHint").textContent=ready?"开关系统代理和 TUN 无需重复授权。移除前请先关闭两个开关。":
      installed?"请先关闭系统代理和 TUN，再点「修复服务」并完成系统授权。":
      "先关闭系统代理和 TUN，再授权安装。之后开关无需重复输入密码，升级后可能需要重新授权。";
    install.hidden=ready;
    install.textContent=installed?"修复服务":"安装服务";
    remove.hidden=!installed;
  } catch(error) {
    $("serviceHint").textContent=error.message;
    if(action==="status") $("serviceState").textContent="无法检查服务";
    // 系统可能已登记服务，但首次连接尚未就绪。仅重读状态，绝不自动重复安装。
    else setTimeout(()=>networkService(), 1500);
    notify(error.message);
  } finally {serviceBusy=false;install.disabled=remove.disabled=false;}
}
$("installService").onclick=()=>networkService("install");
$("removeService").onclick=()=>networkService("remove");

// 大型订阅可能同时展开数千行。表格保留原生复选框，只在容器绑定一次拖动事件，
// 让鼠标、触屏拖动与键盘共享 change 请求，且无需为每行创建画布。
function enableNodeDragging(rows) {
  let drag = null;
  rows.addEventListener('pointerdown', event => {
    const field = event.target.closest('.node-toggle:enabled');
    if (!field || drag || event.button !== 0) return;
    field.setPointerCapture(event.pointerId);
    drag = { field, id: event.pointerId, start: event.clientX, moved: false };
  });
  rows.addEventListener('pointermove', event => {
    if (drag?.id !== event.pointerId) return;
    const dx = event.clientX - drag.start;
    if (!drag.moved && Math.abs(dx) < 4) return;
    drag.moved = true;
    const start = drag.field.checked ? 18 : 0;
    const offset = Math.max(0, Math.min(18, start + dx));
    drag.field.style.setProperty('--slide', offset + 'px');
    drag.field.dataset.drag = offset >= 9 ? 'on' : 'off';
  });
  function end(event) {
    if (drag?.id !== event.pointerId) return;
    const {field, moved} = drag;
    drag = null;
    const next = parseFloat(field.style.getPropertyValue('--slide')) >= 9;
    field.style.removeProperty('--slide');
    delete field.dataset.drag;
    if (!moved || event.type !== 'pointerup') return;
    // 原生 click 会无条件翻转。只有拖过中点才改值，抑制本次指针生成的重复 click。
    const cancel = e => { if (e.detail) e.preventDefault(); };
    field.addEventListener('click', cancel, {once:true});
    setTimeout(() => field.removeEventListener('click', cancel), 0);
    if (field.checked !== next && !field.disabled) {
      field.checked = next;
      field.dispatchEvent(new Event('change', {bubbles:true}));
    }
  }
  for (const name of ['pointerup','pointercancel','lostpointercapture']) rows.addEventListener(name, end);
}
enableNodeDragging($('nodeRows'));
