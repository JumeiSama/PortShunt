"use strict";

const $ = (id) => document.getElementById(id);
const picked = new Set();
let appState = { settings: { allowLan: false, basePort: 20001, theme: "system" }, nodes: [], subscriptions: [], running: false };
let toastTimer = 0;
let settingsDirty = false;

function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (character) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[character]);
}

async function api(path, options = {}) {
  const response = await fetch(`/api${path}`, {
    method: options.method || "GET",
    headers: options.body === undefined ? {} : { "Content-Type": "application/json", "X-Yunlume-UI": "1" },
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
  localStorage.setItem("portweaver-theme", mode);
  if ($("themeMode")) $("themeMode").value = mode;
}

const systemTheme = matchMedia("(prefers-color-scheme: dark)");
systemTheme.addEventListener?.("change", () => {
  if ((localStorage.getItem("portweaver-theme") || "system") === "system") applyTheme("system");
});

const viewTitles = { routing: "规则分流", dashboard: "控制台", nodes: "代理节点", subscriptions: "订阅管理", logs: "运行日志", settings: "应用设置" };
function navigate(view) {
  document.querySelectorAll(".view").forEach((element) => element.classList.toggle("active", element.id === `view-${view}`));
  document.querySelectorAll(".nav-item").forEach((element) => element.classList.toggle("active", element.dataset.view === view));
  $("viewName").textContent = viewTitles[view] || viewTitles.dashboard;
  window.scrollTo(0, 0);
}

document.querySelectorAll("[data-view]").forEach((button) => button.addEventListener("click", () => navigate(button.dataset.view)));
document.querySelectorAll("[data-goto]").forEach((button) => button.addEventListener("click", () => navigate(button.dataset.goto)));

function addressFor(node) { return node.localPort ? `127.0.0.1:${node.localPort}` : "未分配"; }
function delayLabel(node) { return node.delayMs == null ? "未测试" : node.delayMs < 0 ? "连接失败" : `${node.delayMs} ms`; }
function nodeRow(node, selectable) {
  const id = escapeHtml(node.id);
  const address = node.localPort ? `<button class="copy-address" data-copy="${escapeHtml(addressFor(node))}" title="复制代理地址">${escapeHtml(addressFor(node))} ⧉</button>` : "<span class=muted>未分配</span>";
  const delayClass = node.delayMs == null ? "" : node.delayMs < 0 ? "delay-bad" : "delay-good";
  const source = node.subscriptionId ? appState.subscriptions.find((sub) => sub.id === node.subscriptionId)?.name || "订阅" : "手动导入";
  return `<tr data-node="${id}">
    ${selectable ? `<td><input class="node-select" type="checkbox" value="${id}" ${picked.has(node.id) ? "checked" : ""} aria-label="选择 ${escapeHtml(node.name)}"></td>` : `<td><span class="status-dot ${node.listening ? "" : "offline"}" title="${node.listening ? "运行中" : "未监听"}"></span></td>`}
    ${selectable ? `<td><input class="toggle node-toggle" type="checkbox" ${node.enabled ? "checked" : ""} aria-label="启用 ${escapeHtml(node.name)}"></td>` : ""}
    <td>${selectable ? `<button class="star" data-star="${id}" aria-pressed="${Boolean(node.favorite)}" title="${node.favorite ? "取消收藏" : "收藏节点"}" aria-label="收藏 ${escapeHtml(node.name)}">${node.favorite ? "★" : "☆"}</button>` : ""}<div class="node-name">${escapeHtml(node.name)}</div><div class="node-meta">${escapeHtml(source)}</div></td>
    <td><span class="protocol-tag">${escapeHtml(node.protocol.toUpperCase())}</span></td>
    <td class="server-cell" title="${escapeHtml(node.server)}:${node.remotePort}">${escapeHtml(node.server)}:${escapeHtml(node.remotePort)}</td>
    ${selectable ? `<td>${node.localPort ? `<span class="port-input">${escapeHtml(node.localPort)}</span>` : `<span class="muted">待分配</span>`}</td>` : `<td>${escapeHtml(node.localPort || "—")}</td>`}
    <td>${address}</td><td class="${delayClass}">${escapeHtml(delayLabel(node))}</td>
  </tr>`;
}

function renderNodes() {
  const query = ($("searchNodes")?.value || "").trim().toLowerCase();
  const favorites = $("favoritesOnly").getAttribute("aria-pressed") === "true";
  const sorted = [...appState.nodes].sort((a,b) => Number(!!b.favorite) - Number(!!a.favorite));
  const visible = sorted.filter(node => (!favorites || node.favorite) && [node.name, node.server, node.protocol, node.localPort].join(" ").toLowerCase().includes(query));
  for (const id of picked) if (!appState.nodes.some(node => node.id === id)) picked.delete(id);
  $("selectAll").checked = visible.length > 0 && visible.every(node => picked.has(node.id));
  $("nodeRows").innerHTML = visible.map((node) => nodeRow(node, true)).join("");
  $("dashboardRows").innerHTML = sorted.slice(0, 4).map((node) => nodeRow(node, false)).join("");
  $("emptyNodes").textContent = visible.length ? "" : appState.nodes.length ? "没有匹配的节点" : "还没有节点。粘贴分享链接或添加订阅开始。";
  $("nodesCount").textContent = `显示 ${visible.length} / ${appState.nodes.length} 个节点`;
  $("dashboardCount").textContent = `显示 ${Math.min(4, appState.nodes.length)} / ${appState.nodes.length} 个节点`;
  const enabled = appState.nodes.filter((node) => node.enabled).length;
  $("enabledCount").textContent = `已启用 ${enabled} 个`;
  $("metricNodes").textContent = appState.nodes.length;
  $("metricTotal").textContent = enabled;
  $("metricHealthy").textContent = appState.nodes.filter((node) => node.enabled && node.delayMs != null && node.delayMs >= 0).length;
  $("metricPorts").textContent = appState.nodes.filter((node) => node.localPort > 0).length;
  $("nodeCountNav").textContent = appState.nodes.length;
  document.querySelectorAll("#nodeRows .node-toggle").forEach((toggle) => toggle.addEventListener("change", async (event) => {
    const node = appState.nodes.find((candidate) => candidate.id === event.target.closest("tr").dataset.node);
    if (!node) return;
    await api("/nodes/enabled", { method: "POST", body: { ids: [node.id], enabled: event.target.checked } }).then(refresh).catch((error) => { event.target.checked = !event.target.checked; notify(error.message); });
  }));
  document.querySelectorAll(".node-select").forEach((checkbox) => checkbox.addEventListener("change", () => {
    checkbox.checked ? picked.add(checkbox.value) : picked.delete(checkbox.value);
  }));
  document.querySelectorAll("[data-copy]").forEach((button) => button.addEventListener("click", async () => {
    try { await navigator.clipboard.writeText(button.dataset.copy); notify("代理地址已复制"); }
    catch { notify(`代理地址：${button.dataset.copy}`); }
  }));
}

function renderSubscriptions() {
  const target = $("subscriptionCards");
  target.innerHTML = appState.subscriptions.map((subscription) => {
    const count = appState.nodes.filter((node) => node.subscriptionId === subscription.id).length;
    const url = escapeHtml(subscription.host || "本地订阅");
    return `<article class="subscription-card"><div class="subscription-icon">◉</div><div class="subscription-details"><b>${escapeHtml(subscription.name)} <span class="node-meta">· ${count} 个节点</span></b><small title="${url}">${url}</small><small>最近更新：${escapeHtml(subscription.updatedAt || "尚未更新")}</small></div><div class="subscription-actions"><button class="button button-small" data-sub-action="rename" data-sub-id="${escapeHtml(subscription.id)}">重命名</button><button class="button button-small" data-sub-action="refresh" data-sub-id="${escapeHtml(subscription.id)}">刷新</button><button class="button button-small danger" data-sub-action="delete" data-sub-id="${escapeHtml(subscription.id)}">删除</button></div></article>`;
  }).join("");
  $("emptySubscriptions").textContent = appState.subscriptions.length ? "" : "尚未添加订阅。";
  $("subscriptionCountNav").textContent = appState.subscriptions.length;
  target.querySelectorAll("[data-sub-action]").forEach((button) => button.addEventListener("click", async () => {
    const action = button.dataset.subAction;
    if (action === "rename") {
      const sub = appState.subscriptions.find((entry) => entry.id === button.dataset.subId);
      if (!sub) return;
      // 弹窗独立于列表，五秒一次的后台刷新不会覆盖用户正在编辑的文字。
      $("renameForm").dataset.id = sub.id;
      $("renameInput").value = sub.name;
      $("renameError").textContent = "";
      $("renameDialog").showModal();
      $("renameInput").select();
      return;
    }
    try {
      if (action === "refresh") {
        const result = await api("/subscriptions/refresh", { method: "POST", body: { id: button.dataset.subId } });
        notify(`订阅已更新，获取 ${result.updated} 个节点`);
      } else {
        await api("/subscriptions/delete", { method: "POST", body: { id: button.dataset.subId } });
        notify("订阅及其节点已删除");
      }
      await refresh();
    } catch (error) { notify(error.message); }
  }));
}

$("renameInput").addEventListener("input", () => { $("renameError").textContent = ""; });
$("renameCancel").addEventListener("click", () => $("renameDialog").close());
$("renameForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const name = $("renameInput").value.trim();
  const id = $("renameForm").dataset.id;
  if (!name) {
    $("renameError").textContent = "请输入订阅名称";
    return $("renameInput").focus();
  }
  $("renameSave").disabled = true;
  try {
    await api("/subscriptions/rename", { method: "POST", body: { id, name } });
    $("renameDialog").close();
    await refresh();
    notify("订阅名称已修改");
  } catch (error) { $("renameError").textContent = error.message; }
  finally { $("renameSave").disabled = false; }
});

let systemBusy = false;
let preferredNode = "";
function renderSystemProxy() {
  const status = appState.systemProxy || {};
  const active = Boolean(status.nodeId);
  const select = $("systemNode");
  const candidates = appState.nodes.filter(node => node.enabled && node.localPort && node.listening);
  const labels = new Map(appState.subscriptions.map(sub => [sub.id, sub.name]));
  const choices = candidates.map(node => [node.id, `${node.name} · ${labels.get(node.subscriptionId) || "手动导入"} · ${node.localPort}`]);
  if (!choices.length) choices.push(["", appState.running ? "暂无运行中的节点" : "请先启动服务"]);
  // 轮询只在候选列表变动时重建选项，避免用户选择到一半被自动切回。
  const signature = JSON.stringify(choices);
  if (select.dataset.choices !== signature) {
    select.replaceChildren(...choices.map(([id, label]) => new Option(label, id)));
    select.dataset.choices = signature;
  }
  const chosen = [preferredNode, status.nodeId, select.value].find(id => candidates.some(node => node.id === id));
  if (chosen) select.value = chosen;
  const switching = active && select.value !== status.nodeId && Boolean(select.value);
  const problem = status.message || (active && !candidates.some(n => n.id === status.nodeId) && "当前节点配置已变化，请关闭系统代理后重启服务");
  $("systemState").textContent = status.pending ? "待恢复" : active ? (problem ? "需检查" : "已开启") : "已关闭";
  $("systemState").classList.toggle("connected", active && !problem);
  $("systemNetwork").textContent = [status.network, active ? `127.0.0.1:${status.port}` : "HTTP / HTTPS / SOCKS"].filter(Boolean).join("  ·  ");
  select.disabled = !candidates.length || systemBusy || status.pending;
  $("systemEnable").hidden = status.pending || (active && !switching);
  $("systemEnable").textContent = switching ? "切换节点" : "开启系统代理";
  $("systemEnable").disabled = systemBusy || !select.value || Boolean(problem);
  $("systemDisable").hidden = !active && !status.pending;
  $("systemDisable").textContent = status.pending ? "恢复原设置" : "关闭系统代理";
  $("systemDisable").disabled = systemBusy;
  let hint = "仅影响遵循 macOS 代理设置的应用。关闭时恢复原设置。";
  if (!candidates.length) hint = appState.running ? "节点有变化，请先停止再启动服务。" : "启用节点并分配端口，启动服务后即可选择系统代理。";
  if (active) hint = `当前使用 ${appState.nodes.find(n => n.id === status.nodeId)?.name || "本地代理"}，其他节点的独立端口仍可使用。`;
  $("systemHint").textContent = systemBusy ? "正在更新网络设置，请留意 macOS 授权提示…" : problem || hint;
  $("systemHint").classList.toggle("warning", Boolean(problem));
}
$("systemNode").addEventListener("change", event => {
  preferredNode = event.target.value;
  renderSystemProxy();
});
async function changeSystemProxy(enable) {
  const id = $("systemNode").value;
  if (systemBusy || (enable && !id)) return;
  systemBusy = true;
  renderSystemProxy();
  try {
    await api("/system-proxy", { method: "POST", body: enable ? { action: "enable", id } : { action: "disable" } });
    notify(enable ? "系统代理已更新" : "已关闭系统代理并恢复原设置");
  } catch (error) { notify(error.message); }
  finally { systemBusy = false; await refresh(); renderSystemProxy(); }
}
$("systemEnable").addEventListener("click", () => changeSystemProxy(true));
$("systemDisable").addEventListener("click", () => changeSystemProxy(false));

function renderState() {
  const badge = $("serviceBadge");
  badge.classList.toggle("running", appState.running);
  badge.querySelector("span").textContent = appState.running ? "服务运行中" : "服务已停止";
  $("serviceButton").textContent = appState.running ? "■ 停止服务" : "▶ 启动服务";
  $("metricCore").textContent = "已就绪";
  renderWorkspace();
  if (!settingsDirty) {
    $("refreshMinutes").value = String(appState.settings.refreshMinutes || 0);
    $("testMinutes").value = String(appState.settings.testMinutes || 0);
    $("hideOnClose").checked = !!appState.settings.hideOnClose;
    $("basePort").value = appState.settings.basePort || 20001;
    $("allowLan").checked = Boolean(appState.settings.allowLan);
    $("themeMode").value = appState.settings.theme || "system";
    // 后端配置是最终来源，本地缓存只负责首次绘制时避免主题闪烁。
    applyTheme(appState.settings.theme || "system");
  }
  const cores = appState.cores?.cores || [];
  const coreVersion = (name) => cores.find((core) => core.name === name)?.version || "已内置";
  $("mihomoVersion").textContent = coreVersion("mihomo");
  $("xrayVersion").textContent = coreVersion("xray");
  if ($("currentVersion")) $("currentVersion").textContent = appState.version || "0.3.0-preview.1";
  renderNodes();
  renderSubscriptions();
  renderSystemProxy();
}

let refreshSequence = 0;
async function refresh() {
  const sequence = ++refreshSequence;
  try {
    const next = await api("/state");
    if (sequence !== refreshSequence) return;
    appState = next;
    renderState();
  }
  catch (error) { notify(error.message); }
}

$("serviceButton").addEventListener("click", async () => {
  const button = $("serviceButton");
  button.disabled = true;
  try {
    await api(appState.running ? "/stop" : "/start", { method: "POST", body: {} });
    notify(appState.running ? "代理服务已停止" : "代理服务已启动");
    await refresh();
  } catch (error) { notify(error.message); }
  finally { button.disabled = false; }
});

$("importButton").addEventListener("click", async () => {
  const links = $("importLinks").value.trim();
  if (!links) return notify("请先粘贴节点链接或 Clash 配置");
  try {
    const result = await api("/import", { method: "POST", body: { links } });
    $("importLinks").value = "";
    notify(`已导入 ${result.imported} 个节点`);
    await refresh();
  } catch (error) { notify(error.message); }
});

$("assignButton").addEventListener("click", async () => {
  try { const result = await api("/assign", { method: "POST", body: {} }); notify(`已分配 ${result.assigned} 个端口`); await refresh(); }
  catch (error) { notify(error.message); }
});

async function setSelected(enabled) {
  const ids = [...picked];
  if (!ids.length) return notify("请先选择节点");
  try { await api("/nodes/enabled", { method: "POST", body: { ids, enabled } }); picked.clear(); await refresh(); notify(enabled ? "所选节点已启用" : "所选节点已停用"); }
  catch (error) { notify(error.message); }
}
$("enableSelected").addEventListener("click", () => setSelected(true));
$("disableSelected").addEventListener("click", () => setSelected(false));
$("deleteSelected").addEventListener("click", async () => {
  const ids = [...picked];
  if (!ids.length) return notify("请先选择节点");
  try { await api("/nodes/delete", { method: "POST", body: { ids } }); picked.clear(); await refresh(); notify("所选节点已删除"); }
  catch (error) { notify(error.message); }
});
$("selectAll").addEventListener("change", (event) => {
  document.querySelectorAll("#nodeRows .node-select").forEach((checkbox) => {
    checkbox.checked = event.target.checked;
    event.target.checked ? picked.add(checkbox.value) : picked.delete(checkbox.value);
  });
});
$("searchNodes").addEventListener("input", () => { picked.clear(); renderNodes(); });

$("testButton").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  button.disabled = true;
  try {
    const result = await api("/test", { method: "POST", body: {} });
    const failed = result.results.filter((item) => !item.success).length;
    const firstFailure = result.results.find((item) => !item.success);
    const summary = `连接测试完成，成功 ${result.results.length - failed} 个，失败 ${failed} 个`;
    notify(firstFailure?.error ? `${summary}。${firstFailure.error}` : summary);
    await refresh();
  } catch (error) { notify(error.message); }
  finally { button.disabled = false; }
});

$("addSubscription").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  const url = $("subscriptionUrl").value.trim();
  if (!url) return notify("请填写订阅链接");
  button.disabled = true;
  try {
    const result = await api("/subscriptions/add", { method: "POST", body: { name: $("subscriptionName").value.trim(), url } });
    $("subscriptionName").value = "";
    $("subscriptionUrl").value = "";
    notify(`已添加订阅，导入 ${result.imported} 个候选节点`);
    await refresh();
  } catch (error) { notify(error.message); }
  finally { button.disabled = false; }
});

$("settingsForm").addEventListener("submit", async (event) => {
  event.preventDefault();
  const theme = $("themeMode").value;
  applyTheme(theme);
  try {
    await api("/settings", { method: "POST", body: { ...appState.settings, refreshMinutes: Number($("refreshMinutes").value), testMinutes: Number($("testMinutes").value), hideOnClose: $("hideOnClose").checked, allowLan: $("allowLan").checked, basePort: Number($("basePort").value), theme } });
    settingsDirty = false;
    $("settingsNotice").textContent = "设置已保存";
    setTimeout(() => { $("settingsNotice").textContent = ""; }, 2200);
    await refresh();
  } catch (error) {
    settingsDirty = false;
    applyTheme(appState.settings.theme || "system");
    notify(error.message);
  }
});

$("settingsForm").addEventListener("input", () => { settingsDirty = true; });
$("settingsForm").addEventListener("change", () => { settingsDirty = true; });
$("themeMode").addEventListener("change", (event) => applyTheme(event.target.value));
document.querySelectorAll("[data-pick-theme]").forEach((button) => button.addEventListener("click", () => {
  const mode = button.dataset.pickTheme;
  settingsDirty = true;
  $("themeMode").value = mode;
  applyTheme(mode);
}));

$("checkUpdate").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  const result = $("updateResult");
  button.disabled = true;
  button.textContent = "正在检查…";
  result.textContent = "正在连接 GitHub 检查版本…";
  try {
    const info = await api("/update");
    if (info.update_available) {
      result.innerHTML = `发现新版本 <b>${escapeHtml(info.latest_version)}</b>。<a class="link-button" target="_blank" rel="noreferrer" href="${escapeHtml(info.release_url)}">前往下载 →</a>`;
      notify(`发现 Yunlume Proxy ${info.latest_version}`);
    } else {
      result.innerHTML = `当前已是最新版本 <b>${escapeHtml(info.current_version)}</b>`;
      notify("当前已是最新版本");
    }
  } catch (error) { result.textContent = `检查失败：${error.message}`; }
  finally { button.disabled = false; button.textContent = "检查更新"; }
});

async function refreshLogs() {
  try { const result = await api("/logs"); $("logOutput").textContent = result.logs.join("\n") || "暂无运行日志"; }
  catch (error) { notify(error.message); }
}
$("refreshLogs").addEventListener("click", refreshLogs);
document.querySelector('[data-view="logs"]').addEventListener("click", refreshLogs);
