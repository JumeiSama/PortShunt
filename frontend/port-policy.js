"use strict";

// 用同一个编辑器管理已绑定、待重绑和暂时闲置的号码。状态轮询只接收预警，
// 仅在用户主动打开面板时从受保护的接口读取允许列表和用户名。
(() => {
  const dialog = $("policyDialog"), confirmDialog = $("policyConfirm");
  const text = s => window.psT?.(s) || s;
  const post = body => api("/ports/policy",{method:"POST",body,signal:AbortSignal.timeout(30000)});
  const alerts = {
    limit:"已用完配额，已停止转发", warning:"已达到预警比例",
    storage:"无法读取或保存用量，已停止转发。请检查磁盘或重置用量。",
    invalid:"策略无效，已拒绝局域网访问。请重新保存。"
  };
  let models = {}, current = 0, busy = false, dirty = false, ticket = 0, previous = {};
  let accept = null, usageTimer = 0, usageTurn = 0;
  window.psSyncPolicy = entries => {
    const all = Object.keys(entries);
    const badge = $("policyCount");
    badge.hidden = !all.length;
    badge.textContent = all.length || "";
    const fresh = all.filter(p => previous[p] !== entries[p]);
    if (fresh.length) {
      const p = fresh.find(p => entries[p] !== "warning") || fresh[0];
      const label = alerts[entries[p]];
      if (label) notify(":" + p + " · " + text(label));
    }
    previous = entries;
  };

  function setBusy(value) {
    busy = value;
    const locked = value || !current;
    $("policyFields").disabled = $("savePolicy").disabled = locked;
    $("removePolicy").disabled = locked;
    $("policyPort").disabled = locked;
    $("closePolicy").disabled = $("cancelPolicy").disabled = value;
  }
  function notice(message = "",error = false) {
    $("policyStatus").textContent = message;
    $("policyStatus").classList.toggle("delay-bad",error);
  }
  function showUsage(model) {
    const usage = model.usage;
    $("policyUsage").hidden = !usage && !model.invalid;
    $("policyMeter").textContent = usage ? bytes(usage.used) + " / " + bytes(usage.limit) : "";
    $("policyGauge").hidden = $("resetPolicy").hidden = !usage;
    const code = model.invalid ? "invalid" : usage?.alert;
    $("policyAlert").textContent = alerts[code] || "";
    $("policyGauge").value = usage ? Math.min(100,usage.used / usage.limit * 100) : 0;
    $("policyUsage").classList.toggle("warn",!!code);
  }

  // 只有在查看有配额的端口时轮询这一条账单。旧端口或重置前发出的请求不能覆盖新读数。
  function watchUsage() {
    clearTimeout(usageTimer);
    const turn = ++usageTurn, port = current, model = models[port];
    if (!model?.usage || !dialog.open) return;
    usageTimer = setTimeout(async () => {
      if (turn !== usageTurn || !dialog.open) return;
      if (!document.hidden && !busy && !confirmDialog.open) {
        try {
          const data = await post({action:"usage",port,revision:model.revision});
          if (turn !== usageTurn || !dialog.open || busy) return;
          Object.assign(model,data);
          showUsage(model);
        } catch (error) {
          if (turn === usageTurn && dialog.open && !busy) notice(error.message,true);
        }
      }
      if (turn === usageTurn) watchUsage();
    }, 3000);
  }
  function fields() {
    const lan = $("policyLan").value, local = lan === "local", auth = !local && $("policyAuth").checked;
    $("policyNetworksRow").hidden = lan !== "allow";
    $("policyNetworks").required = lan === "allow";
    $("policyAuthRow").hidden = local;
    $("policyCredentials").hidden = $("policyAuthHint").hidden = !auth;
    $("policyUser").required = auth;
    $("policyPassword").required = auth && (!models[current]?.requireAuth || models[current].username !== $("policyUser").value.trim());
    $("policyPassword").placeholder = $("policyPassword").required ? "8 至 255 字节" : "留空保留原密码";
    $("policyLanHint").textContent = local ? "只允许本机回环访问。" :
      !appState.settings.allowLan ? "全局局域网访问已关闭，此策略不会自动开启监听。" :
      appState.pendingRestart ? "局域网监听范围以运行中的设置为准，重启多端口后应用全局修改。" :
      lan === "allow" ? "每行一条 IPv4 地址或 CIDR，最多 64 条。" : "允许访问此端口的设备取决于全局局域网开关。";
    const unlimited = Number($("policyLimit").value) === 0;
    $("policyCycle").disabled = $("policyWarning").disabled = unlimited;
  }
  function select(port) {
    current = Number(port) || 0;
    $("policyPort").value = String(current);
    const model = models[current] || {};
    $("policyLan").value = model.lan || "inherit";
    $("policyNetworks").value = (model.networks || []).join("\n");
    $("policyAuth").checked = !!model.requireAuth;
    $("policyUser").value = model.username || "";
    $("policyPassword").value = "";
    $("policyLimit").value = model.limitMiB || 0;
    $("policyCycle").value = model.cycle || "month";
    $("policyWarning").value = model.warning || 80;
    $("removePolicy").hidden = !model.revision;
    $("policyContext").textContent = !current ? "请先将节点加入固定端口。" :
      !appState.nodes.some(n=>n.enabled && Number(n.localPort)===current) ? "此号码未绑定，重新使用时仍会应用策略。" : "";
    showUsage(model);
    watchUsage();
    fields();
    dirty = false;
    notice();
    setBusy(busy);
  }
  function choices(preferred) {
    const names = new Map(appState.nodes.filter(n=>n.enabled && n.localPort).map(n=>[Number(n.localPort),n.name]));
    for (const [p,record] of Object.entries(appState.portInfo || {})) {
      if (record.missing) names.set(Number(p),record.missing);
    }
    for (const p of Object.keys(models)) {
      if (!names.has(+p)) names.set(+p,text("未绑定"));
    }
    const sorted = [...names.keys()].sort((a,b)=>a-b);
    $("policyPort").replaceChildren(...sorted.map(p=>{
      const suffix = models[p]?.usage?.alert || models[p]?.invalid ? " ⚠" : models[p] ? " ✓" : "";
      return new Option(":" + p + " · " + names.get(p) + suffix,String(p));
    }));
    select(names.has(preferred) ? preferred : sorted.find(p=>models[p]?.usage?.alert || models[p]?.invalid) || sorted[0]);
  }
  async function open(port) {
    if (busy || dialog.open) return;
    const turn = ++ticket;
    models = {};
    current = 0;
    $("policyPort").replaceChildren();
    $("removePolicy").hidden = true;
    $("policyContext").textContent = "";
    $("policyPassword").value = $("policyUser").value = $("policyNetworks").value = "";
    $("policyFields").hidden = true;
    setBusy(true);
    notice("正在读取…");
    dialog.showModal();
    try {
      const list = await post({action:"list"});
      if (turn !== ticket || !dialog.open) return;
      models = list;
      choices(port);
      $("policyFields").hidden = !current;
    } catch (e) { notice(e.message,true); }
    finally {
      if (turn === ticket) {
        setBusy(false);
        (current ? $("policyPort") : $("closePolicy")).focus();
      }
    }
  }
  function close() {
    if (busy) return;
    if (dirty) ask("放弃未保存的修改？","关闭后将清除未保存的端口策略。","放弃修改",()=>dialog.close());
    else dialog.close();
  }
  function ask(title, detail, label, action) {
    $("policyQuestion").textContent=title;
    $("policyEffect").textContent=detail;
    $("confirmPolicy").textContent=label;
    accept=action;
    confirmDialog.showModal();
  }
  $("confirmPolicy").onclick=()=>{
    const action=accept;
    confirmDialog.close();
    action?.();
  };
  $("keepPolicy").onclick=()=>confirmDialog.close();
  confirmDialog.onclose=()=>{accept=null;};
  $("policyPort").onchange=event=>{
    const p=Number(event.target.value);
    if (!dirty) {select(p); return;}
    event.target.value=String(current);
    ask("放弃未保存的修改？","切换号码后将清除当前修改。","切换端口",()=>select(p));
  };
  $("policyFields").oninput=()=>{dirty=true;notice();fields();};
  $("policyFields").onchange=()=>{dirty=true;fields();};
  $("openPortPolicies").onclick=()=>open(0);
  $("portPolicy").onclick=()=>open(portDraft?.port);
  $("cancelPolicy").onclick=$("closePolicy").onclick=close;
  dialog.oncancel=event=>{event.preventDefault();close();};
  dialog.onclose=()=>{
    // 密码既不回填也不在后台保留，切换到另一号码时重新读取受保护的数据。
    ++ticket;
    ++usageTurn;
    clearTimeout(usageTimer);
    dirty=false;
    current=0;
    models={};
    $("policyPassword").value=$("policyUser").value=$("policyNetworks").value="";
  };
  async function apply(action) {
    if (busy || !current) return;
    const port=current;
    const model=models[port] || {};
    const data={action,port,revision:model.revision || ""};
    if (action === "save") {
      const lan=$("policyLan").value;
      const auth=lan !== "local" && $("policyAuth").checked;
      data.form={
        lan,networks:lan==="allow" ? $("policyNetworks").value.split(/\r?\n/).map(v=>v.trim()).filter(Boolean) : [],
        requireAuth:auth,username:auth ? $("policyUser").value.trim() : "",password:auth ? $("policyPassword").value : "",
        limitMiB:Number($("policyLimit").value),warning:Number($("policyWarning").value) || 80,cycle:$("policyCycle").value
      };
    }
    ++usageTurn;
    clearTimeout(usageTimer);
    setBusy(true);
    notice("正在保存…");
    try {
      models=await post(data);
      if (action==="reset") {
        showUsage(models[port] || {});
        notice("已重置此端口用量");
      } else {
        dirty=false;
        dialog.close();
        notify(action==="save" ? "端口策略已保存" : "已移除端口策略");
      }
      await refresh().catch(error=>notify(error.message));
    } catch (error) {notice(error.message,true);}
    finally {setBusy(false);watchUsage();}
  }
  $("policyForm").onsubmit = event => {
    event.preventDefault();
    if (busy) return;
    const old=models[current];
    if (old?.usage && old.cycle!==$("policyCycle").value && Number($("policyLimit").value)>0) {
      ask("更换重置周期？","新周期将从零开始计量。","保存策略",()=>apply("save"));
    } else void apply("save");
  };
  $("resetPolicy").onclick=()=>ask("重置本期用量？","本期已用流量将清零，超额的端口可以继续转发。","重置用量",()=>apply("reset"));
  $("removePolicy").onclick=()=>ask("移除此号码的策略？","移除后取消配额和认证，访问权限跟随全局局域网开关。","移除策略",()=>apply("remove"));
})();
