'use strict';
// 定时任务由后端持有。窗口收起和重新打开不会启动第二份检测，常规状态轮询只拿提醒数。
let lastHealthAlert=0,readHealthAlert=0;
function renderHealthNotice(notice){
  const unread=notice?.latest>readHealthAlert?notice?.count||0:0;
  $('healthCount').hidden=!unread;
  $('healthCount').textContent=String(unread);
  if(unread&&notice.latest>lastHealthAlert&&!document.hidden){
    lastHealthAlert=notice.latest;
    if(!$('healthDialog').open)notify(monitorText('固定端口的出口 IP 已变化，请在端口健康中查看。'));
  }
}

(()=>{
  const dlg=$('healthDialog'),t=monitorText,esc=escapeHtml;
  let data=null,busy=false,revision=0,limit=80,selection=new Set(),selectedIds=[],rendered='';
  const ms=n=>Number.isFinite(n)?Math.round(n)+' ms':'—';
  const percent=n=>Number.isFinite(n)?(n*100).toFixed(1)+'%':'—';
  const issue=(bad,text)=>'<small class="'+(bad?'issue':'healthy')+'">'+esc(t(text))+'</small>';
  const stamp=at=>at?formatDate(at,true):'—';
  const message=text=>{$('healthMessage').textContent=text;};
  const notice=text=>{$('healthStatus').textContent=text;};

  // 重复 IP 的比较必须属于同一轮。旧轮次即使恰好同名，也不作为本次冲突提示。
  function collect(){
    const nodes=new Map(appState.nodes.map(n=>[n.id,n]));
    const subscriptions=new Map(appState.subscriptions.map(s=>[s.id,s.name]));
    const ports=[],counts=new Map(),history=[];
    const {scores={},progress={},ports:observed={},apps}=data;
    for(const [key,p] of Object.entries(observed)){
      const port=Number(key),owner=nodes.get(p.id),exit=nodes.get(p.exitId);
      if(!owner||!owner.enabled||owner.localPort!==port)continue;
      const reading=p.reading;
      const listening=!!(p.listening&&owner.listening&&!p.blocked),score=scores[p.exitId];
      const appsHere=Object.entries(apps?.ports?.[key]||{}).sort((a,b)=>b[1]-a[1]);
      const dialing=appState.portsHealth?.events?.[key];
      const lastFailure=dialing&&!dialing.ok&&dialing.age<60;
      const reason=p.blocked?'前置或出口失效':p.quotaBlocked?'端口配额已用尽或不可用':!listening?'未监听':lastFailure?'最近拨号失败':
        reading&&!reading.addresses.length?'未取得 IP 回显':score?.streak?'最近一次测速失败':'';
      const note=appState.portInfo?.[key];
      const row={port,id:p.id,name:owner.name,exit:exit?.name,exitId:p.exitId,score,reading,listening,reason,quotaBlocked:p.quotaBlocked,
        note:[note?.note,...(note?.tags||[]).map(tag=>'#'+tag)].filter(Boolean).join(' · '),apps:appsHere};
      ports.push(row);
      if(listening&&reading&&reading.round===progress.round){
        for(const {ip} of reading.addresses)counts.set(ip,(counts.get(ip)||0)+1);
      }
    }
    for(const [key,meta] of Object.entries(appState.portInfo||{})){
      if(meta.missing&&!observed[key])ports.push({port:Number(key),name:meta.missing,note:meta.note,reason:'待重新绑定',apps:[]});
    }
    ports.sort((a,b)=>a.port-b.port);
    for(const row of ports){
      row.duplicate=row.listening&&row.reading?.round===progress.round&&row.reading?.addresses.some(a=>counts.get(a.ip)>1);
    }
    for(const [id,score] of Object.entries(scores)){
      const node=nodes.get(id);
      if(node)history.push({id,name:node.name,score,note:subscriptions.get(node.subscriptionId)||t('手动导入'),reason:score.streak?'最近一次测速失败':''});
    }
    history.sort((a,b)=>b.score.lastAt-a.score.lastAt);
    return {ports,counts,history,issues:ports.filter(p=>p.reason),repeated:ports.filter(p=>p.duplicate)};
  }
  function scoreCell(score,showMean){
    if(!score?.samples)return '<b>—</b><small>'+t('尚无默认测速样本')+'</small>';
    const rate=percent(score.successRate),last=score.lastMs===null?t('失败'):ms(score.lastMs);
    if(showMean)return '<b>'+t('最近测速')+' · '+last+'</b><small>'+stamp(score.lastAt)+'</small><small>'+t('连续失败')+' '+score.streak+'</small>';
    return '<b>'+rate+' · '+score.samples+' '+t('次')+'</b><small>'+t('平均延迟')+' '+ms(score.meanMs)+'</small>'+
      '<small>'+t('抖动')+' '+ms(score.jitterMs)+'</small>';
  }
  function drawAddresses(row,counts){
    if(!row.reading)return '<b>—</b><small>'+t('暂无回显记录')+'</small>';
    const {addresses,at}=row.reading;
    const html=addresses.map(a=>{
      const duplicate=row.duplicate&&counts.get(a.ip)>1;
      const info=[a.country||t('地区未知'),a.asn?'AS'+a.asn:t('ASN 未知')];
      if(duplicate)info.push(t('重复')+' ×'+counts.get(a.ip));
      return '<b>'+esc(a.ip)+'</b><small'+(duplicate?' class="issue"':'')+'>'+esc(info.join(' · '))+'</small>';
    }).join('');
    return (html||'<b>'+t('未取得 IP 回显')+'</b>')+'<small>'+stamp(at)+'</small>';
  }
  function drawApps(row){
    const total=row.apps.reduce((sum,[,n])=>sum+n,0);
    const names=row.apps.map(([app,n])=>esc(app||t('未识别'))+' ×'+n);
    const list=names.length?'<small>'+names.slice(0,3).join(' · ')+(names.length>3?' …':'')+'</small>':'';
    const label=!data.apps?t('短时记录已暂停'):data.apps.limited?t('部分采样'):t('活动连接');
    const button=row.listening?'<button class="link-button" data-jump-port="'+row.port+'">'+t('查看连接')+' ↗</button>':'';
    return '<b>'+label+(data.apps?' '+total:'')+'</b>'+list+button;
  }
  function drawRow(row,counts){
    if(!row.port){
      const state=row.reason?issue(true,row.reason):issue(false,'最近测速成功');
      return '<div class="health-row"><div><b>'+esc(row.name)+'</b><small>'+esc(row.note)+'</small></div><div>'+state+
        '</div><div>'+scoreCell(row.score,false)+'</div><div>'+scoreCell(row.score,true)+'</div></div>';
    }
    const state=row.reason?issue(true,row.reason):issue(false,'监听中');
    const route=esc(row.name)+(row.exitId&&row.exitId!==row.id?' → '+esc(row.exit):'');
    const owner='<b>:'+row.port+' · '+route+'</b>'+(row.note?'<small>'+esc(row.note)+'</small>':'')+state;
    return '<div class="health-row" data-health-port="'+row.port+'"><div>'+owner+'</div><div>'+drawAddresses(row,counts)+
      '</div><div>'+scoreCell(row.score,false)+(row.score?.samples?'<small>'+t('最近测速')+' '+(row.score.lastMs===null?t('失败'):ms(row.score.lastMs))+'</small>':'')+
      '</div><div>'+drawApps(row)+'</div></div>';
  }
  function renderChanges(){
    const events=data.changes||[],unread=data.notice?.count||0;
    $('healthChanges').hidden=!events.length;
    $('healthChangesTitle').textContent=t('IP 变化')+' · '+events.length+(unread?' · '+t('未读')+' '+unread:'');
    $('healthAck').hidden=!unread;
    const html=events.map(e=>'<div><small>'+stamp(e.at)+'</small><b>:'+Number(e.port)+'</b> · '+esc(e.before)+' → '+esc(e.after)+'</div>').join('');
    if($('healthEvents').innerHTML!==html)$('healthEvents').innerHTML=html;
    renderHealthNotice(data.notice);
  }
  function match(row,query){
    if(!query)return true;
    const fields=[row.name,row.exit,row.port,row.note,...(row.apps||[]).map(([name])=>name)];
    for(const a of row.reading?.addresses||[])fields.push(a.ip,a.country,a.asn?'AS'+a.asn:'');
    return fields.join(' ').toLowerCase().includes(query);
  }
  document.addEventListener('portshunt:language',()=>{if(dlg.open)render()});
  function render(){
    if(!data)return;
    const {ports,issues,repeated,counts,history}=collect(),mode=$('healthMode').value;
    const query=$('healthQuery').value.trim().toLowerCase(),progress=data.progress||{};
    const scope=mode==='nodes'?history:mode==='repeat'?repeated:mode==='issues'?issues:
      mode==='current'?ports.filter(p=>selection.has(p.id)):ports;
    const shown=scope.filter(row=>match(row,query));
    selectedIds=shown.filter(row=>row.listening&&!row.quotaBlocked).map(row=>row.id);
    const cards=[['all','监听 / 固定端口',ports.filter(p=>p.listening).length+' / '+ports.length],['issues','需检查',issues.length],
      ['repeat','重复 IP 的端口',repeated.length],['nodes','24 h 测速节点',history.length]];
    const summary=cards.map(([value,label,n])=>'<button data-health-mode="'+value+'" aria-pressed="'+(mode===value)+'"><small>'+t(label)+'</small><b>'+n+'</b></button>').join('');
    if($('healthSummary').innerHTML!==summary)$('healthSummary').innerHTML=summary;
    $('healthInterval').value=String(data.minutes||0);
    $('healthScan').hidden=!!progress.active||mode==='nodes';
    $('healthScan').textContent=t('检测当前列表')+' · '+selectedIds.length;
    $('healthScan').disabled=!selectedIds.length||busy||!!appState.pendingRestart;
    $('healthCancel').hidden=!progress.active;
    $('healthClear').disabled=busy||!!progress.active;
    const title=progress.active?(progress.automatic?'监控中':'检测中'):progress.canceled?'已取消':'检测完成';
    const parts=[shown.length+' / '+scope.length,t('近 24 小时测速成功率')];
    if(progress.total)parts.push(t(title)+' '+progress.done+' / '+progress.total);
    if(progress.skipped)parts.push(t('已跳过变更线路')+' '+progress.skipped);
    if(appState.pendingRestart)parts.push(t('请先重启服务以应用节点和分流变更'));
    if(data.error)parts.push(t(data.error));
    notice(parts.join(' · '));
    const html=shown.slice(0,limit).map(row=>drawRow(row,counts)).join('')||'<div class="empty-state">'+
      t(mode==='nodes'?'暂无测速记录，请先使用默认网址测速':'没有符合条件的端口')+'</div>';
    // 轮询期间保留键盘焦点与可复制的文本选区。数据没有变化时不替换节点。
    const list=$('healthRows');
    if(rendered!==html){
      const focused=list.contains(document.activeElement)?document.activeElement.dataset.jumpPort:'';
      list.innerHTML=html;rendered=html;
      if(focused)list.querySelector('[data-jump-port="'+Number(focused)+'"]')?.focus({preventScroll:true});
    }
    $('healthMore').hidden=shown.length<=limit;
    renderChanges();
  }

  // 仅从允许的计数、枚举、布尔值生成故障报告。不能直接复制配置、日志、接口返回值
  // 或界面文本，它们可能含有访问习惯、订阅凭据、应用名和用户备注。
  function report(){
    const {ports,issues,repeated,history}=collect();
    const valid=text=>/^[a-z0-9._+-]{1,32}$/i.test(text||'')?text:'—';
    const status=enabled=>t(enabled?'已开启':'已关闭');
    const result=[
      'PortShunt '+valid(appState.version)+' · '+valid(appState.platform)+' · '+stamp(Date.now()),
      [t('多端口代理')+' '+status(appState.running),t('系统代理')+' '+status(appState.systemProxy?.nodeId),'TUN '+status(appState.tun?.enabled)].join(' · '),
      [t('DNS 记录')+' '+status(appState.settings.network?.dnsLog),t('待重启')+' '+status(appState.pendingRestart),t('内核告警')+' '+status(!!appState.portsHealth?.warning)].join(' · '),
      [t('监听 / 固定端口')+' '+ports.filter(p=>p.listening).length+' / '+ports.length,t('需检查')+' '+issues.length,t('重复 IP 的端口')+' '+repeated.length].join(' · '),
      [t('24 h 测速节点')+' '+history.length,t('测速样本')+' '+history.reduce((n,h)=>n+h.score.samples,0),t('IP 变化')+' '+(data.changes?.length||0)].join(' · ')
    ];
    const reasons=new Map();
    for(const row of issues)reasons.set(row.reason,(reasons.get(row.reason)||0)+1);
    for(const [reason,count] of reasons)result.push(t(reason)+' ×'+count);
    return result.join('\n');
  }

  let reading=false;
  async function request(action='list',extra={}){
    const update=action!=='list';
    if(!dlg.open||busy||(!update&&reading))return;
    const seq=++revision;
    if(update){
      busy=true;message('');
      for(const id of ['healthScan','healthClear','healthInterval','healthCancel','healthAck'])$(id).disabled=true;
    }else reading=true;
    try{
      const result=await portPost('/ports/health',{action,...extra});
      if(!dlg.open||seq!==revision)return;
      data=result;
      if(action==='ack')readHealthAlert=Math.max(readHealthAlert,extra.latest);
      if(action==='clear')message(t('健康记录已清空'));
      if(action==='watch')message(t(result.minutes?'已开启 IP 变化监控':'已关闭 IP 变化监控'));
      $('healthReport').disabled=false;
    }catch(e){
      if(seq===revision)message(e.message);
    }finally{
      if(!update)reading=false;
      if(seq===revision){
        busy=false;
        for(const id of ['healthInterval','healthCancel','healthAck'])$(id).disabled=false;
        render();
      }
    }
  }
  $('openHealth').onclick=()=>{
    selection=new Set(batchPorts().map(n=>n.id));
    $('healthMode').value=picked.size||selection.size<appState.nodes.filter(n=>n.enabled).length?'current':'all';
    $('healthQuery').value='';limit=80;
    $('healthReport').disabled=$('healthScan').disabled=$('healthClear').disabled=true;
    $('healthChanges').hidden=true;
    $('healthChanges').open=!$('healthCount').hidden;
    $('healthMore').hidden=true;
    $('healthCancel').hidden=true;
    $('healthInterval').disabled=true;
    message('');notice(t('正在读取…'));
    dlg.showModal();$('healthBody').scrollTop=0;request();
  };
  $('healthClose').onclick=()=>dlg.close();
  dlg.onclose=()=>{
    revision++;busy=false;reading=false;data=null;
    $('healthRows').replaceChildren();rendered='';
    $('healthSummary').replaceChildren();$('healthEvents').replaceChildren();
    $('healthQuery').value='';
  };
  $('healthSummary').onclick=event=>{
    const tile=event.target.closest('[data-health-mode]');
    if(!tile)return;
    $('healthMode').value=tile.dataset.healthMode;$('healthMode').onchange();
  };
  $('healthMode').onchange=$('healthQuery').oninput=()=>{limit=80;render()};
  $('healthMore').onclick=()=>{limit+=80;render()};
  $('healthScan').onclick=()=>{
    if(!selectedIds.length||busy)return;
    const ids=[...selectedIds];
    if(!confirm(t('仅经所选监听端口访问 IP 回显、IPQuery 和 gstatic 进行检测。继续？')+'\n'+t('端口数量')+' '+ids.length))return;
    request('scan',{ids});
  };
  $('healthCancel').onclick=()=>request('cancel',{round:data.progress.round});
  $('healthAck').onclick=()=>request('ack',{latest:data.notice.latest});
  $('healthClear').onclick=()=>{
    if(confirm(t('清空本机所有节点的测速历史、端口检测和 IP 变化记录？监控间隔保持不变。')))request('clear');
  };
  $('healthInterval').onchange=()=>{
    if(!data||busy)return;
    const minutes=Number($('healthInterval').value);
    if(minutes&&!data.minutes&&!confirm(t('将定期经所有监听端口访问 icanhazip 或 ident.me。间隔会保存，IP 和提醒仅保留在本次运行内。开启监控？'))){
      $('healthInterval').value=String(data.minutes);return;
    }
    request('watch',{minutes});
  };
  $('healthPrivacy').onclick=()=>{
    const help=$('healthHelp');help.hidden=!help.hidden;
    $('healthPrivacy').setAttribute('aria-expanded',String(!help.hidden));
  };
  $('healthReport').onclick=async()=>{
    if(!data)return;
    try{await navigator.clipboard.writeText(report());message(t('脱敏报告已复制，仅包含状态与计数。'));}
    catch{message(t('无法写入剪贴板'));}
  };
  $('healthRows').onclick=event=>{
    const port=Number(event.target.closest('[data-jump-port]')?.dataset.jumpPort);
    if(!port)return;
    dlg.close();
    $('connectionScopes').querySelector('[data-scope-id=ports]').click();
    $('requestState').querySelector('[data-state=active]').click();
    $('protocolFilter').value='';$('connectionFilter').value='in:'+port;
    $('connectionFilter').oninput();
    navigate('connections');
  };
  // 对话框关闭后不保留地址、应用记录或列表定时器发出的网络请求。
  setInterval(()=>{if(dlg.open&&!document.hidden)request();},1800);
})();
