"use strict";

// 表单提交完整的 TUN 设置。运行期间只锁定这一组，其余设置仍可使用，
// 校验失败保留原始输入；轮询在有草稿时由外部统一跳过 fillTunOptions。
function fillTunOptions(value = {}) {
  $("tunStack").value = value.stack || "mixed";
  $("tunMtu").value = value.mtu ?? 1500;
  $("tunInterface").value = value.interface || "";
  $("tunStrict").checked = !!value.strictRoute;
  $("tunDns").checked = value.dnsHijack ?? true;
  $("tunExclusions").value = value.excludeAddress || "";
}
function readTunOptions() {
  return {stack:$("tunStack").value, mtu:Number($("tunMtu").value),
    interface:$("tunInterface").value.trim(), strictRoute:$("tunStrict").checked,
    dnsHijack:$("tunDns").checked, excludeAddress:$("tunExclusions").value.trim()};
}
$("tunDefaults").onclick = () => {
  fillTunOptions();
  // 直接写 checked 不会触发 change；即使草稿阻止了下一轮回填，也要马上同步滑块。
  document.dispatchEvent(new Event("portshunt:settings"));
  $("tunStack").dispatchEvent(new Event("change", {bubbles:true}));
};
$("tunOptions").ontoggle = async () => {
  if (!$("tunOptions").open) return;
  try {
    const interfaces = await api("/interfaces");
    $("tunInterfaces").replaceChildren(...interfaces.map(name => new Option(name,name)));
  } catch (error) { $("tunFieldHint").textContent = error.message; }
};

// PAC 脚本仅在主动展开时按需读取。没有新草稿才允许重载，防止切换页面时
// 将自定义脚本替换成旧值，或在授权校验失败后保存一个空值。
let pacBusy = false, pacLoaded = false, pacDraft = false;
function lockPac() {
  const active = !!(appState.systemProxy?.nodeId || appState.systemProxy?.pending);
  const locked = !pacLoaded || pacBusy || active;
  const changed = $("pacFields").disabled !== locked;
  $("pacFields").disabled = locked;
  $("pacState").textContent = appState.pacEnabled ? "已启用" : "已关闭";
  $("pacExample").disabled = !!$("pacScript").value.trim();
  if (changed) document.dispatchEvent(new Event("portshunt:settings"));
}
async function requestPac(body) {
  if (pacBusy) return;
  pacBusy = true;
  lockPac();
  $("pacNotice").textContent = "";
  try {
    const state = await api("/settings/pac", {method:"POST",body,signal:AbortSignal.timeout(12000)});
    $("pacEnabled").checked = state.enabled;
    $("pacScript").value = state.script;
    appState.pacEnabled = state.enabled;
    pacLoaded = true;
    pacDraft = false;
    if (body) $("pacNotice").textContent = "已保存，下次开启系统代理时生效。";
  } catch (e) { $("pacNotice").textContent = e.message; }
  finally { pacBusy = false; lockPac(); }
}
$("pacPanel").ontoggle = () => {
  if ($("pacPanel").open && !pacDraft) void requestPac(null);
};
$("pacForm").oninput = () => {
  pacDraft = true;
  lockPac();
  $("pacNotice").textContent = "有未保存的修改";
};
$("pacDefault").onclick = () => {
  $("pacScript").value = "";
  $("pacForm").oninput();
};
$("pacExample").onclick = () => {
  $("pacScript").value = [
    "function FindProxyForURL(url, host) {",
    '  if (isPlainHostName(host) || host === "127.0.0.1" ||',
    '      host === "::1" || shExpMatch(host, "*.example.org")) return "DIRECT";',
    '  return "{{PROXY}}";',
    "}"
  ].join("\n");
  $("pacForm").oninput();
  $("pacScript").focus();
};
$("pacForm").onsubmit = event => {
  event.preventDefault();
  if (!$("pacFields").disabled) void requestPac({enabled:$("pacEnabled").checked,script:$("pacScript").value});
};

const dashboardCards = {
  routes:[".route-console","系统出口与实时状态"],
  monitor:[".monitor-pair","流量曲线与固定端口"],
  quality:[".quality","IP 纯净度"],
  services:[".service-tile","流媒体与 AI 检测"],
  usage:[".usage-tile","总用量"],
  subscription:[".subscription-tile","当前订阅"]
};
const defaultCards = Object.keys(dashboardCards);
let savedLayout = "", displayBusy = false;
function screenSettings() {
  const value = appState.display || {};
  return {language:value.language || "zh-CN",dashboard:value.dashboard?.length ? value.dashboard : defaultCards};
}
function drawLayout(visible) {
  const deck = document.querySelector("#view-dashboard .deck");
  const key = visible.join("/");
  if (savedLayout === key) return;
  const wasVisible = id => savedLayout.split("/").includes(id);
  // 交换两个统计卡片不改变检测线路。只有展示的检测项目发生变化时才重新调度，
  // 防止用户每次拖动卡片都触发 IP 或流媒体请求。
  const changedChecks = ["quality","services"].some(id => wasVisible(id) !== visible.includes(id));
  // 隐藏出口卡时让开关留在首页，避免移除系统代理页的重复 TUN 后失去入口。
  const fallback = $("networkFallback");
  fallback.hidden = visible.includes("routes");
  (fallback.hidden ? deck.querySelector(".runtime") : fallback).append($("networkControls"));
  savedLayout = key;
  let pendingTile;
  // 移动完整节点，保留画布、事件监听器和状态。禁用的卡片不参与布局。
  // 只在布局确实变化时移动，避免周期刷新打断焦点或打开中的菜单。
  for (const id of [...new Set([...visible,...defaultCards])]) {
    if (!Object.hasOwn(dashboardCards,id)) continue;
    const node = deck.querySelector(dashboardCards[id][0]);
    node.hidden = !visible.includes(id);
    deck.append(node);
    node.classList.remove("expand-card");
    if (node.hidden) continue;
    // 半宽卡片遇到新的整行区域或列表末尾时填满当前行，保持拖放的顺序。
    if (!node.classList.contains("wide")) {
      pendingTile?.classList.add("expand-card");
      pendingTile = null;
    } else {
      pendingTile = pendingTile ? null : node;
    }
  }
  pendingTile?.classList.add("expand-card");
  // 检测入口原本位于 IP 卡片中。用户只保留服务检测时，将同一个控件
  // 移到服务标题栏，这样两种布局都能更换检测出口，不会误操作本机网络。
  const onlyService = !visible.includes("quality") && visible.includes("services");
  const slot = onlyService ? $("refreshServices") : $("inspectExit");
  slot.before($("exitScope"));
  $("serviceScope").hidden = onlyService;
  if (changedChecks && typeof exitSignature !== "undefined") exitSignature = undefined;
}
function syncPersonalization() {
  const value = screenSettings();
  if (!displayBusy) {
    $("displayLanguage").value = value.language;
    window.psSetLanguage?.(value.language);
    drawLayout(value.dashboard);
  }
  const tunLocked = !!appState.tun?.enabled;
  if ($("tunFields").disabled !== tunLocked) {
    $("tunFields").disabled = tunLocked;
    document.dispatchEvent(new Event("portshunt:settings"));
  }
  lockPac();
  $("tunFieldHint").textContent = $("tunFields").disabled ? "请先关闭 TUN 再修改参数。" : "";
}
async function persistDisplay(change) {
  if (displayBusy) throw new Error("正在保存，请稍后再试");
  displayBusy = true;
  $("displayLanguage").disabled = $("dashboardSave").disabled = true;
  $("dashboardDefault").disabled = $("dashboardCancel").disabled = true;
  layoutList.inert = true;
  try {
    const result = await api("/settings/display",{method:"POST",body:{...screenSettings(),...change}});
    appState.display = result;
    // 丢弃提交前发出的状态请求，避免陈旧响应短暂恢复上一版布局。
    refreshSequence++;
  } finally {
    displayBusy = false;
    $("displayLanguage").disabled = $("dashboardSave").disabled = false;
    $("dashboardDefault").disabled = $("dashboardCancel").disabled = false;
    layoutList.inert = false;
    syncPersonalization();
  }
}
$("displayLanguage").onchange = async event => {
  try { await persistDisplay({language:event.target.value}); }
  catch (e) { notify(e.message); }
};

const layoutList = $("dashboardItems");
function updateArrows() {
  for (const row of layoutList.children) {
    row.querySelector("[data-shift='-1']").disabled = !row.previousElementSibling;
    row.querySelector("[data-shift='1']").disabled = !row.nextElementSibling;
  }
}
function layoutEditor(visible) {
  $("dashboardError").textContent = "";
  layoutList.replaceChildren();
  let moving;
  // 拖放和按钮共用排序逻辑，只平移真正发生换位的行。快速连续操作从
  // 画面里的当前位置接续，不等动画结束，也不推迟键盘焦点或表单提交。
  function reorder(row, target, after) {
    const animate = !matchMedia("(prefers-reduced-motion: reduce)").matches;
    const positions = new Map();
    if (animate) for (const item of layoutList.children) positions.set(item,item.getBoundingClientRect().top);
    if (after) target.after(row);
    else target.before(row);
    updateArrows();
    for (const [item, top] of positions) {
      item.slide?.cancel();
      const dy = top - item.getBoundingClientRect().top;
      if (dy) item.slide = item.animate([{transform:"translateY("+dy+"px)"},{transform:"none"}],
        {duration:200,easing:getComputedStyle(item).getPropertyValue("--ease").trim()});
    }
  }
  function clearDrop() {
    layoutList.querySelector("[data-over]")?.removeAttribute("data-over");
  }
  for (const id of new Set([...visible,...defaultCards])) {
    if (!Object.hasOwn(dashboardCards,id)) continue;
    const name = dashboardCards[id][1];
    const row = document.createElement("div");
    row.draggable = true;
    row.dataset.item = id;
    row.innerHTML = '<label><input type="checkbox"><span></span></label>';
    row.querySelector("input").checked = visible.includes(id);
    row.querySelector("span").textContent = name;
    for (const delta of [-1,1]) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "button button-small";
      button.dataset.shift = delta;
      button.textContent = delta < 0 ? "↑" : "↓";
      button.title = delta < 0 ? "上移" : "下移";
      button.setAttribute("aria-label", (window.psT?.(button.title) || button.title) + " " + (window.psT?.(name) || name));
      button.onclick = () => {
        const target = delta < 0 ? row.previousElementSibling : row.nextElementSibling;
        if (target) reorder(row, target, delta > 0);
        (button.disabled ? row.querySelector("input") : button).focus();
      };
      row.append(button);
    }
    row.ondragstart = event => {
      moving = row;
      event.dataTransfer.setData("text/plain",id);
      event.dataTransfer.effectAllowed = "move";
    };
    row.ondragover = event => {
      if (!moving || moving === row) return;
      event.preventDefault();
      clearDrop();
      const after = moving.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING;
      row.style.setProperty("--drop-line", after ? "-2px" : "2px");
      row.setAttribute("data-over","");
    };
    row.ondragleave = event => { if (!row.contains(event.relatedTarget)) clearDrop(); };
    row.ondrop = event => {
      if (!moving || row===moving) return;
      event.preventDefault();
      clearDrop();
      reorder(moving, row, moving.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING);
      moving = null;
    };
    row.ondragend = () => { clearDrop(); moving = null; };
    layoutList.append(row);
  }
  updateArrows();
}
layoutList.onchange = () => { $("dashboardError").textContent = ""; };
$("editDashboard").onclick = () => {
  layoutEditor(screenSettings().dashboard);
  // WebKit 的鼠标点击不会自动聚焦按钮。打开前指定触发源，让原生对话框
  // 在取消、Esc 和保存后都能把键盘焦点交回同一处。
  $("editDashboard").focus({preventScroll:true});
  $("dashboardDialog").showModal();
};
$("dashboardDialog").oncancel = event => { if (displayBusy) event.preventDefault(); };
$("dashboardDefault").onclick = () => layoutEditor(defaultCards);
$("dashboardCancel").onclick = () => $("dashboardDialog").close();
$("dashboardForm").onsubmit = async event => {
  event.preventDefault();
  const dashboard = [...layoutList.children].filter(row => row.querySelector("input").checked).map(row => row.dataset.item);
  if (!dashboard.length) { $("dashboardError").textContent = "请至少保留一张卡片"; return; }
  try {
    await persistDisplay({dashboard});
    $("dashboardDialog").close();
    if (appState.catalog) syncExitSelection(appState.catalog);
  } catch (e) { $("dashboardError").textContent = e.message; }
};

// 目录在原表单中定位，保留未保存的输入和浏览器校验。平滑滚动期间直接标出目标，
// 避免下划线逐个闪过中途经过的分组。手动滚动结束后按实际位置重新计算。
function setupSettingsIndex() {
  const page = $("view-settings"), index = $("settingsIndex");
  const header = document.querySelector(".topbar");
  let frame = 0, settling = 0;
  function mark(button) {
    const previous = index.querySelector("[aria-current]");
    if (previous === button) return;
    previous?.removeAttribute("aria-current");
    button.setAttribute("aria-current", "location");
  }
  function settle() {
    clearTimeout(settling);
    settling = setTimeout(() => { settling = 0; sync(); }, 160);
  }
  const groups = [...index.querySelectorAll("[data-section]")].map(button => {
    const title = $(button.dataset.section);
    const panel = title.closest(".panel");
    if (title.tagName === "H2") title.tabIndex = -1;
    button.addEventListener("click", event => {
      const smooth = !matchMedia("(prefers-reduced-motion: reduce)").matches;
      mark(button);
      if (smooth) settle();
      panel.scrollIntoView({block:"start", behavior:smooth ? "smooth" : "instant"});
      // 键盘操作后可以继续 Tab 到该组字段；鼠标点击不应给整行标题画焦点框。
      if (event.detail === 0) title.focus({preventScroll:true});
    });
    return {button,panel};
  });
  function sync() {
    if (frame || !page.classList.contains("active")) return;
    if (settling) return settle();
    frame = requestAnimationFrame(() => {
      frame = 0;
      if (settling || !page.classList.contains("active")) return;
      // Windows 在标题栏下的容器里滚动，其余平台滚动窗口本身。接近页尾时
      // 最后一组可能无法贴顶，避免此时仍然显示上一组。
      const scroller = document.querySelector(".windows .app-shell") || document.scrollingElement;
      const bottom = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
      const edge = index.getBoundingClientRect().bottom + 12;
      let current = groups[0];
      for (const group of groups) {
        if (bottom || group.panel.getBoundingClientRect().top <= edge) current = group;
      }
      mark(current.button);
    });
  }
  // 英文、放大字体和窄窗口可能让标题或目录换行，实时按实际高度预留空间。
  const resize = new ResizeObserver(() => {
    if (!page.classList.contains("active")) return;
    page.style.setProperty("--header-height", header.offsetHeight + "px");
    page.style.setProperty("--index-height", index.offsetHeight + "px");
    sync();
  });
  for (const el of [header,index,page]) resize.observe(el);
  document.addEventListener("scroll", sync, {capture:true, passive:true});
}
setupSettingsIndex();
