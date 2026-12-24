"use strict";
const portPost=(path,body)=>api(path,{method:"POST",body});
let portDraft=null, portMeters={}, measuring=false, scanning=false;
const portAddresses=new Map();
// 与代理组共用不受面板裁剪的提示层，键盘聚焦时同样可见。
// 直接绑定原生图标，避免文字增强组件重新挂载后把 SVG 替换为空字符串。
for(const button of document.querySelectorAll("#portTools .icon-action,#testButton")){
  attachHint(button,()=>[button.getAttribute("aria-label"),button.getAttribute("aria-description")].filter(Boolean).join(" · "));
}
// 固定端口可显式启用候选。出口变化后立即清理上一身份的 IP，延迟返回的旧请求同样不再写入。
const routeIdentity=n=>JSON.stringify([n.id,appState.portRules,appState.advanced?.revision,appState.advanced?.ports?.[n.id]?.selected]);
function portAction(port,m){
  const label=[m?.note,...(m?.tags||[]).map(t=>"#"+t)].filter(Boolean).join(" · ");
  return '<button class="manage-port" '+(label?'translate="no" ':'')+'data-manage="'+Number(port)+'" title="'+escapeHtml(label||"备注、流量与上游节点")+'">'+escapeHtml(label||"管理端口")+' ↗</button>';
}
function batchPorts(){
  // 有勾选时仅操作勾选的端口，无勾选时使用当前筛选结果。
  return picked.size?appState.nodes.filter(n=>n.enabled&&picked.has(n.id)):shownNodes.filter(n=>n.enabled);
}
function updatePortCount(){
  if(scope!=="selected")return;
  const list=batchPorts(),count=list.filter(n=>n.listening).length;
  $("portSummary").textContent=(picked.size?"已勾选 ":"当前列表 ")+list.length+" · 监听中 "+count;
  $("exportPorts").disabled=!list.length;
  $("scanPorts").disabled=scanning||!count;
}
function renderPortTools(selected){
  renderHealthNotice(appState.exitChanges);
  window.psSyncPolicy?.(appState.portAlerts || {});
  $("portTools").hidden=!selected;
  $("portColumn").textContent=selected?"本次流量 / 连接":"服务器";
  $("searchNodes").placeholder="搜索节点、端口、备注或标签";
  const lost=Object.entries(appState.portInfo||{}).filter(([,m])=>m.missing);
  $("lostPorts").hidden=!lost.length;
  $("lostPorts").innerHTML=lost.map(([p,m])=>'<div><b>:'+Number(p)+' · 待重绑</b><span>'+escapeHtml([m.note,m.missing].filter(Boolean).join(" · "))+' · 已保留，禁止转发</span><button class="button button-small" data-manage="'+Number(p)+'">重新绑定</button></div>').join("");
  const ids=new Map(appState.nodes.filter(n=>n.listening).map(n=>[n.localPort,routeIdentity(n)]));
  for(const [p,v] of portAddresses)if(ids.get(p)!==v.id)portAddresses.delete(p);
  if(selected){updatePortCount();paintMeters();paintIps();}
}
function paintMeters(){
  const max=Math.max(1,...Object.values(portMeters).map(m=>m.upload+m.download));
  for(const cell of $("nodeRows").querySelectorAll("[data-meter]")){
    const m=portMeters[cell.dataset.meter];
    const sum=m?m.upload+m.download:0;
    // 这里通过 innerHTML 比较避免每秒重建表格。先翻译固定标签让比较结果始终稳定。
    const active=appState.running && Number.isFinite(m?.active)?m.active:0;
    const html='<div class="meter-values"><b>'+byteReading(sum)+'</b> <span>'+active+' '+(window.psT?.('活跃')||'活跃')+'</span></div>'+
      '<div class="meter-line"><i style="width:'+(sum/max*100)+'%"></i></div>';
    if(cell.innerHTML!==html)cell.innerHTML=html;
  }
  if(portDraft){
    const m=portMeters[portDraft.port]||{};
    $("portStats").innerHTML=[["下载",bytes(m.download||0)],["上传",bytes(m.upload||0)],["活跃",appState.running?m.active||0:0],["累计连接",m.connections||0]].map(([k,v])=>'<div><small>'+k+'</small><b>'+v+'</b></div>').join("")+'<small>本次运行按端口采样，极短连接可能遗漏。'+escapeHtml(portAddresses.get(portDraft.port)?.addresses.join(" · ")||"")+'</small>';
  }
}
setInterval(async()=>{
  if(measuring||!onPage("nodes")||(scope!=="selected"&&!portDraft))return;
  measuring=true;
  try{portMeters=(await api("/traffic")).usage?.fixed||{};paintMeters();}
  catch{$("portSummary").textContent="暂时无法读取流量";}
  finally{measuring=false;}
},1000);
function paintIps(){
  const counts=new Map();
  for(const v of portAddresses.values())for(const ip of v.addresses)counts.set(ip,(counts.get(ip)||0)+1);
  for(const cell of $("nodeRows").querySelectorAll("[data-ip]")){
    const record=portAddresses.get(Number(cell.dataset.ip));
    const ips=record?.addresses||[],dup=ips.find(ip=>counts.get(ip)>1);
    cell.classList.toggle("delay-bad",!!dup);
    cell.textContent=dup?"重复 ×"+counts.get(dup)+" · "+dup:ips[0]||(record?"检测失败":"");
    cell.title=ips.map(ip=>ip+" · "+counts.get(ip)+" 个端口").join("\n");
  }
  const repeats=[...counts.values()].filter(v=>v>1).length;
  const failed=[...portAddresses.values()].filter(v=>!v.addresses.length).length;
  if(!scanning)$("scanSummary").textContent=portAddresses.size?repeats+" 个重复 IP · "+failed+" 个失败 · 仅本轮结果":"";
}
$("scanPorts").onclick=async()=>{
  const queue=batchPorts().filter(n=>n.listening),total=queue.length;
  if(!total||scanning)return;
  scanning=true;portAddresses.clear();updatePortCount();paintIps();
  $("scanSummary").textContent="检测中 0 / "+total;
  // 限制同时回显的端口数，避免大订阅占满本地连接。失败记录绝不作为同一地址分组。
  async function worker(){
    while(queue.length){
      const n=queue.shift(), identity=routeIdentity(n);
      let addresses=[];
      try{const r=await portPost("/ports/ip",{scope:"ports",id:n.id});if(r.port===n.localPort)addresses=r.addresses;}catch{}
      if(appState.nodes.some(v=>routeIdentity(v)===identity&&v.localPort===n.localPort&&v.listening))portAddresses.set(n.localPort,{id:identity,addresses});
      $("scanSummary").textContent="检测中 "+portAddresses.size+" / "+total;
      paintIps();
    }
  }
  try{await Promise.all(Array.from({length:5},worker));}
  finally{scanning=false;updatePortCount();paintIps();}
};
// 搜索只缩小当前的未分配候选，结果不会自动套用。清除筛选时尽量保留
// 已明确选择的节点，重新打开另一个端口时则清空，避免串用上次的选择。
function populateTargets(preserve=true){
  const filter=$("portQuery").value.trim().toLowerCase(),select=$("portTarget");
  const sources=new Map(appState.subscriptions.map(s=>[s.id,s.name]));
  const previous=preserve?select.value:"";
  select.replaceChildren(new Option(portDraft.id?"保持当前节点":"暂不绑定",""));
  for(const n of appState.nodes){
    const name=[sources.get(n.subscriptionId)||"手动",n.name,n.server+":"+n.remotePort].join(" · ");
    if(n.enabled||!name.toLowerCase().includes(filter))continue;
    const option=new Option(name,n.id);
    option.setAttribute("translate","no");
    select.add(option);
    if(n.id===previous)option.selected=true;
  }
  const count=select.options.length-1;
  $("targetCount").textContent=count?count+" 个可用节点":"没有匹配的节点";
  $("targetCount").hidden=$("portQuery").hidden;
}
$("portQuery").oninput=()=>populateTargets();
// 回车仅将焦点交给候选列表，避免输入搜索词时误提交整个管理窗口。
$("portQuery").onkeydown=e=>{
  if(e.key==="Enter"&&!e.isComposing){e.preventDefault();$("portTarget").focus();}
};
$("filterTargets").onclick=()=>{
  const query=$("portQuery");
  query.hidden=!query.hidden;
  $("filterTargets").setAttribute("aria-expanded",String(!query.hidden));
  if(query.hidden)query.value="";
  populateTargets();
  if(!query.hidden)query.focus();
};
// 首页摘要跳转至多端口页，端口编辑只在完整列表打开。
$("view-nodes").addEventListener("click",event=>{
  const btn=event.target.closest("[data-manage]");
  if(!btn)return;
  const port=Number(btn.dataset.manage),n=appState.nodes.find(n=>n.enabled&&n.localPort===port),m=appState.portInfo?.[port];
  portDraft={port,id:n?.id||null};
  $("portTitle").textContent=":"+port+" · "+(n?.name||m?.missing);
  $("portNote").value=m?.note||"";
  $("portTags").value=(m?.tags||[]).join(", ");
  $("portError").textContent=$("portQuery").value="";
  $("releasePort").hidden=!!n;
  $("portRoute").hidden=!n;
  $("portCommands").hidden=!n;
  $("portQuery").hidden=true;
  $("filterTargets").setAttribute("aria-expanded","false");
  populateTargets(false);paintMeters();$("portDialog").showModal();
  // 只提供选择，保存前绝不改动原端口。避免将身份绑定到另一个同名节点。
  if(btn.classList.contains("fix-exit")) $("portTarget").focus();
});
$("portDialog").onclose=()=>{portDraft=null;};
$("portCancel").onclick=()=>$("portDialog").close();
async function savePort(release){
  const tags=[...new Set($("portTags").value.split(/[,，]/).map(s=>s.trim()).filter(Boolean))];
  $("portForm").inert=true;
  try{
    await portPost("/ports/change",{...portDraft,release,note:$("portNote").value,tags,target:$("portTarget").value||null});
    $("portDialog").close();await refresh();notify(release?"已释放保留端口":"端口设置已保存");
  }catch(e){$("portError").textContent=e.message;}
  finally{$("portForm").inert=false;}
}
$("portForm").onsubmit=e=>{e.preventDefault();savePort(false);};
$("releasePort").onclick=()=>{if(confirm("释放后此号码可分给其他节点，原备注和标签会被清除。继续？"))savePort(true);};

// 只拼接本机数字端口，任何来自订阅的文字都不会进入命令。点击只写剪贴板。
function setupCommands(container,getPort){
  container.innerHTML='<small>复制代理命令</small>'+["Terminal","PowerShell","CMD"].map(k=>'<button class="link-button" type="button" data-shell="'+k+'">'+k+'</button>').join("");
  container.onclick=async e=>{
    const shell=e.target.dataset.shell,port=getPort();
    if(!shell||!Number.isInteger(port)||port<1024||port>65535)return;
    const http="http://127.0.0.1:"+port;
    const vars={http_proxy:http,https_proxy:http,all_proxy:"socks5h://127.0.0.1:"+port};
    const cmd=Object.entries(vars).map(([key,value])=>shell==="CMD"?'set "'+key.toUpperCase()+'='+value+'"':shell==="PowerShell"?"$env:"+key.toUpperCase()+"='"+value+"'":"export "+key+"='"+value+"'").join(shell==="CMD"?"\r\n":"\n");
    let tip;
    try{await navigator.clipboard.writeText(cmd);tip="已复制 · :"+port;}
    catch{tip="剪贴板不可用";}
    container.querySelector("small").textContent=tip;
  };
}
setupCommands($("portCommands"),()=>portDraft?.port);
// 入口关闭时也允许打开对话框查看原因。只复制已启用入口的真实端口，
// 不向终端写入离线配置中的旧地址。轮询期间保留“已复制”结果。
const commands = $("systemCommands");
setupCommands(commands,()=>appState.systemProxy?.port);
function systemCommands(reset=false){
  const port=appState.systemProxy?.port;
  if (!reset && commands.dataset.port===String(port)) return;
  commands.dataset.port=String(port);
  commands.querySelector("small").setAttribute("role","status");
  commands.querySelector("small").textContent=port ? "127.0.0.1:"+port : "请先开启系统代理";
  for (const button of commands.querySelectorAll("button")) button.disabled=!port;
}
$("openCommands").onclick=()=>{systemCommands(true); $("commandsDialog").showModal();};
$("closeCommands").onclick=()=>$("commandsDialog").close();
let customAccent=false;
function readLook(){
  return {accent:customAccent?$("accent").value:"",fontSize:Number($("fontSize").value),blur:Number($("railBlur").value),glass:Number($("glassLevel").value),shadow:Number($("cardShadow").value)};
}
function previewLook(){
  const a=readLook(),root=document.documentElement,css=root.style;
  if(a.accent){
    css.setProperty("--chosen",a.accent);
    root.dataset.accent="custom";
  }else{css.removeProperty("--chosen");delete root.dataset.accent;}
  css.setProperty("--ui-size",a.fontSize+"px");
  css.setProperty("--rail-blur",a.blur+"px");
  css.setProperty("--glass-opacity",a.glass+"%");
  css.setProperty("--panel-alpha",String(1-a.glass*.0022));
  css.setProperty("--frost",a.glass*.24+"px");
  // 仅更新共享变量，滑动不会重建卡片或重置折叠、键盘焦点和实时图表。
  css.setProperty("--shadow-intensity",String(a.shadow/100));
  root.toggleAttribute("data-no-card-shadow",a.shadow===0);
  $("cardShadowOut").textContent=a.shadow+"%";
  for(const id of ["fontSize","railBlur","glassLevel"])$(id+"Out").textContent=$(id).value+(id==="glassLevel"?"%":" px");
}
function setLook(a={}){
  customAccent=!!a.accent;
  $("accent").value=a.accent||"#185bda";
  $("fontSize").value=a.fontSize??14;
  $("railBlur").value=a.blur??18;
  $("glassLevel").value=a.glass??65;
  $("cardShadow").value=a.shadow??45;
  previewLook();
}
for(const id of ["accent","fontSize","railBlur","glassLevel","cardShadow"])$(id).oninput=()=>{if(id==="accent")customAccent=true;previewLook();};
$("resetLook").onclick=()=>{setLook();$("fontSize").dispatchEvent(new Event("input",{bubbles:true}));};
function drawBypass(){
  const hosts=[...new Set($("bypass").value.split(/\r?\n/).map(s=>s.trim()).filter(Boolean))];
  // 常规轮询不能替换用户正在按下或用键盘聚焦的按钮。
  const pills=$("bypassPills"), signature=JSON.stringify(hosts);
  if(pills.dataset.signature===signature)return;
  pills.dataset.signature=signature;
  pills.replaceChildren();
  for(const host of hosts.slice(0,128)){
    const pill=document.createElement("button");
    pill.type="button";pill.textContent=host+" ×";pill.title="移除 "+host;
    pill.onclick=event=>{
      const index=[...pills.children].indexOf(pill);
      $("bypass").value=hosts.filter(h=>h!==host).join("\n");
      $("bypass").dispatchEvent(new Event("input",{bubbles:true}));
      if(event.detail===0)(pills.children[index] || pills.lastElementChild || $("bypass")).focus({preventScroll:true});
    };
    $("bypassPills").append(pill);
  }
}
$("bypass").oninput=drawBypass;
function loadAdvanced(){
  for(const key of ["dnsPolicy","fakeFilter","bypass"])$(key).value=appState.settings.network?.[key]||"";
  setLook(appState.settings.appearance);
  drawBypass();
}
$("openDns").onclick=event=>{
  navigate("logs");
  const journal=$("dnsJournal");
  if(journal.open)void showDns();
  else journal.open=true;
  if(event.detail===0)journal.querySelector("summary").focus({preventScroll:true});
};
let dnsSeq=0;
async function showDns(clear=false){
  if(!onPage("logs")||!$("dnsJournal").open)return;
  const seq=++dnsSeq;
  try{
    const {rows}=await monitor("system",clear?"dns-clear":"dns");
    if(seq!==dnsSeq)return;
    $("dnsCount").textContent=rows.length+" / 200";
    const markup=rows.map(r=>'<div class="dns-item"><small>'+escapeHtml(r.time)+'</small><span><b>'+escapeHtml(r.host)+'</b><small>'+escapeHtml(r.kind+" · "+(r.addresses.join(", ")||"无结果"))+'</small></span><span>'+escapeHtml(r.server)+'</span><b>'+(r.cached?"命中缓存":r.ms==null?"—":Number(r.ms)+" ms")+'</b></div>').join("");
    const target=$("dnsRows");
    const content=JSON.stringify([appState.settings.network?.dnsLog,rows]);
    if(target.dataset.seq!==content){
      target.dataset.seq=content;
      target.innerHTML=markup||'<p>'+(appState.settings.network?.dnsLog?"等待系统代理规则内核的 A / AAAA 应答":"请在应用设置开启 DNS 查询记录并保存")+'</p>';
    }
  }catch(e){$("dnsMessage").textContent=e.message;}
}
$("dnsJournal").ontoggle=()=>showDns();
$("clearDns").onclick=()=>showDns(true);
setInterval(()=>showDns(),2000);
$("dnsTest").onsubmit=async e=>{
  e.preventDefault();
  try{
    $("dnsMessage").textContent="查询中…";
    const r=await monitor("system","dns-query",$("dnsHost").value.trim());
    $("dnsMessage").textContent=r.active===false?"请先开启系统代理或 TUN":r.result?.join(" · ")||"未返回地址，请检查 DNS 设置";
    showDns();
  }catch(err){$("dnsMessage").textContent=err.message;}
};
const flushButtons=[$("flushDns"),$("flushFake")];
for(const button of flushButtons){
  button.onclick=async()=>{
    const fake=button.id==="flushFake";
    if(fake&&!await confirmInApp("清理 Fake-IP","清除虚拟地址映射可能中断已有连接，继续？","清理 Fake-IP"))return;
    // 两个清理动作共用一个反馈位置。请求完成前不允许交叉提交，以免旧响应覆盖新状态。
    const note=$("dnsActionNote"), focused=document.activeElement===button;
    for(const control of flushButtons)control.disabled=true;
    button.setAttribute("aria-busy","true");
    note.textContent="正在处理…";
    try{
      const reply=await monitor("system",fake?"fake-flush":"dns-flush");
      note.textContent=reply.active?(fake?"已清理 Fake-IP 映射":"已清理 DNS 缓存"):"请先开启系统代理或 TUN";
    }catch(e){note.textContent=e.message;}
    finally{
      button.removeAttribute("aria-busy");
      for(const control of flushButtons)control.disabled=false;
      if(focused&&document.activeElement===document.body&&onPage("settings"))button.focus({preventScroll:true});
    }
  };
}
