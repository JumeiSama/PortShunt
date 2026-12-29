'use strict';
// 官网截图专用示例响应，与 src/api.rs 的公开界面结构保持一致。
// 只返回 example 域名与文档保留地址，不读取真实配置、不启动内核、不代表实测成绩。
const fs = require('node:fs');
const path = require('node:path');
const version = JSON.parse(fs.readFileSync(path.join(__dirname, '../tauri.conf.json'))).version;
const MB = 1024 ** 2, GB = 1024 ** 3;
const capturedAt = '2026-12-18T10:28:00+08:00';
const unix = Math.floor(Date.parse(capturedAt) / 1000);
const cities = ['香港', '东京', '新加坡', '洛杉矶', '伦敦', '法兰克福'];
const nodes = ['personal', 'office'].flatMap((subscriptionId, source) => cities.map((city, i) => ({
  id: `${subscriptionId}-${i}`, name: `${city} ${source ? '02' : '01'}`, protocol: ['vless', 'trojan', 'ss'][i % 3],
  server: `${['hk', 'jp', 'sg', 'us', 'uk', 'de'][i]}.${subscriptionId}.example`, remotePort: 443,
  localPort: !source && i === 0 ? 20001 : source && i === 1 ? 20002 : 0,
  enabled: !source && i === 0 || !!source && i === 1,
  listening: !source && i === 0 || !!source && i === 1,
  subscriptionId, favorite: i < 2, delayMs: [42, 71, 86, 168, 192, 205][i] + source * 5,
})));
const groups = [
  { id: 'default', name: '默认出口', kind: 'select', selected: 'asia', members: ['asia', 'auto', ...nodes.filter(n => n.subscriptionId === 'personal').map(n => n.id)] },
  { id: 'asia', name: '亚洲线路', kind: 'select', selected: 'personal-0', members: ['personal-0', 'personal-1', 'personal-2'] },
  { id: 'global', name: '全球线路', kind: 'select', selected: 'personal-3', members: ['personal-3', 'personal-4', 'personal-5'] },
  { id: 'auto', name: '自动选择', kind: 'url-test', selected: 'personal-0', members: ['personal-0', 'personal-1', 'personal-2'] },
];
const rules = [
  'DOMAIN-SUFFIX,example.org,DIRECT', 'DOMAIN-SUFFIX,cdn.example,全球线路',
  'RULE-SET,广告过滤,REJECT', 'RULE-SET,办公站点,全球线路',
  'GEOSITE,cn,DIRECT', 'GEOIP,CN,DIRECT', 'MATCH,亚洲线路',
];
function state(platform = 'macos') {
  return {
    version, platform, running: true, pendingRestart: false, nodes,
    portInfo: { 20001: { note: '浏览器环境 A', tags: ['个人'] }, 20002: { note: '浏览器环境 B', tags: ['办公'] } },
    settings: { allowLan: false, systemPort: 7890, basePort: 20001, theme: 'system', refreshMinutes: 360, testMinutes: 30, hideOnClose: true, restoreSystemProxy: false,
      network: { ipv6: false, tcpConcurrent: true, unifiedDelay: true, sniff: true, geoAuto: true, guard: false, dns: '' },
      rules: [{ kind: 'suffix', value: 'ads.example', action: 'drop' }, { kind: 'cidr', value: '192.168.0.0/16', action: 'direct' }],
    },
    subscriptions: ['personal', 'office'].map((id, i) => ({
      id, name: i ? '办公网络' : '个人网络', host: `${id}.example`, updatedAt: capturedAt,
      local: false, downloadRoute: i ? 'proxy' : 'direct', groupCount: i ? 2 : 3,
      quota: { total: (i ? 500 : 250) * GB, upload: (i ? 8 : 12) * GB, download: (i ? 62 : 133) * GB, expire: 1800028800 },
      assets: i ? [] : [
        { name: '亚洲节点', category: 'proxy', kind: 'http', count: 3, size: 6240, interval: 3600, updated: unix, stale: false },
        { name: '广告过滤', category: 'rule', kind: 'http', behavior: 'domain', format: 'mrs', count: 12580, size: 184320, interval: 86400, updated: unix, stale: false },
        { name: '办公站点', category: 'rule', kind: 'http', behavior: 'classical', format: 'yaml', count: 48, size: 4096, interval: 86400, updated: unix, stale: false },
      ],
    })),
    catalog: { source: 'personal', mode: 'rule', catchall: 'asia', groups, rules: rules.length, skipped: 0 },
    systemProxy: { nodeId: platform === 'windows' ? null : 'personal-0', port: 7890, pending: false, message: '' },
    tun: { enabled: true, device: platform === 'windows' ? 'PortShunt' : 'utun4', uplink: platform === 'windows' ? 'Ethernet' : 'en0', ipv6: false },
    cores: JSON.parse(fs.readFileSync(path.join(__dirname, '../resources/cores/manifest.json'))),
    databases: ['GEOIP', 'GEOSITE', 'IP-ASN'].map((name, i) => ({ name, size: (12 + i * 4) * MB, updated: unix })),
  };
}
function traffic() {
  return {
    system: { available: true, up: 95000, down: 3400000, uploadTotal: 4 * MB, downloadTotal: 120 * MB, memory: 62 * MB, connections: 21 },
    ports: { available: true, up: 45000, down: 1800000, uploadTotal: 2 * MB, downloadTotal: 74 * MB, memory: 35 * MB, connections: 12 },
    usage: { fixed: {
      20001: { upload: MB, download: 44 * MB, active: 7, connections: 83 },
      20002: { upload: MB, download: 30 * MB, active: 5, connections: 62 },
    }, system: { total: 124 * MB, upload: 4 * MB, download: 120 * MB, apps: { Safari: 110 * MB, Mail: 10 * MB } }, ports: { total: 76 * MB, upload: 2 * MB, download: 74 * MB, apps: { '浏览器环境 A': 45 * MB, '浏览器环境 B': 30 * MB } },
      device: { available: true, up: 182000, down: 6200000, uploadTotal: 6 * MB, downloadTotal: 320 * MB } },
  };
}
// 与真实编辑器共享数据契约。只使用保留网段和域名，截图、交互测试均不需要本机订阅。
function subscriptionDocument(key){
  const nodes=['香港 01','香港 02','东京 01','新加坡 01','洛杉矶 01','台北 01','东京 02','新加坡 02'];
  const providers=['亚太线路','备用线路'];
  const probe='https://check.example/generate_204';
  const originalGroups=[
    {name:'节点选择',type:'select',proxies:['自动选择','故障转移','香港 01','东京 01','新加坡 01','DIRECT']},
    {name:'自动选择',type:'url-test',proxies:nodes.slice(0,3),use:[providers[0]],url:probe,interval:300,tolerance:50,lazy:false},
    {name:'国外媒体',type:'select',proxies:['节点选择','香港 01','东京 01','新加坡 01']},
    {name:'开发服务',type:'select',proxies:['节点选择','自动选择','DIRECT']},
    {name:'故障转移',type:'fallback',proxies:nodes.slice(0,5),url:probe,interval:300},
    {name:'流量均衡',type:'load-balance',proxies:nodes.slice(2),url:probe,interval:300,strategy:'round-robin'},
    {name:'国内服务',type:'select',proxies:['DIRECT','节点选择']},
    {name:'漏网之鱼',type:'select',proxies:['节点选择','DIRECT']}
  ];
  const originalRules=['DOMAIN-SUFFIX,code.example,开发服务','DOMAIN-SUFFIX,media.example,国外媒体','DOMAIN-KEYWORD,music,国外媒体','PROCESS-NAME,Transmission,DIRECT','IP-CIDR,192.168.0.0/16,DIRECT,no-resolve','GEOIP,CN,国内服务','MATCH,漏网之鱼'];
  const file=require("js-yaml").dump({
    mode:'rule',proxies:nodes.map((name,i)=>({name,type:'http',server:'192.0.2.'+(10+i),port:8080})),
    'proxy-groups':originalGroups,rules:originalRules
  },{noRefs:true,lineWidth:-1,flowLevel:2});
  const editor={nodes,providers,groups:originalGroups.map(g=>g.name)};
  if(key==='file')return {text:file,revision:'file-v1'};
  if(key==='rules')return {revision:'rules-v1',custom:true,editor:{...editor,edges:[2,1],original:originalRules},
   text:['DOMAIN-SUFFIX,team.example,节点选择','DOMAIN,api.example,开发服务',...originalRules.slice(0,-1),'DST-PORT,853,DIRECT',originalRules.at(-1)].join('\n')};
  if(key==='proxy-groups')return {revision:'groups-v1',custom:false,editor,
   text:require("js-yaml").dump(originalGroups,{noRefs:true})};
  throw Error('未知的模拟订阅区块');
}
function response(url, body = {}, platform) {
  switch (url) {
    case '/api/subscriptions/document': return subscriptionDocument(body.section);
    // 官网仅展示示例配置。正式应用首次启动时不占用任何全局组合键。
    case '/api/shortcuts': return { bindings: {open:'Super+Shift+P',system:'Super+Shift+J',restore:'Ctrl+Alt+S',tun:'Ctrl+Alt+T',test:'Ctrl+Alt+D'}, unavailable:[] };
    case '/api/autostart': return { enabled: false };
    case '/api/network-service': return { installed: true, ready: true };
    case '/api/logs': return { logs: [
      '10:32:01 [连接] Safari → 固定端口 :10001 → 香港 01 · 目标端口 443',
      '10:32:03 [连接] Mail → TUN → 直连 · 目标端口 993',
      '10:32:06 [连接] Firefox → TUN → 亚洲线路 → 新加坡 02 · 目标端口 443',
      '10:32:08 [连接] Safari → TUN → 丢弃 · 目标端口 443',
      '10:32:12 [连接] 音乐（推断） → TUN → 自动选择 → 东京 01 · 目标端口 443',
    ] };
    case '/api/lan': return [{interface:platform === 'windows' ? 'Wi-Fi' : 'en0', ip:'192.168.1.24'}];
    case '/api/state': return state(platform);
    case '/api/traffic': return traffic();
    case '/api/history': {
      // 所有维度都来自同一批示例总数，避免图表和排行榜的统计口径不一致。
      const count=body.period==='month'?18:body.period==='week'?5:1;
      const days=Array.from({length:count},(_,i)=>({
        date:'2026-12-'+(19-count+i),upload:[80,54,122,95,82][i%5]*MB,download:[340,680,550,780,490][i%5]*MB,
      }));
      const upload=days.reduce((s,d)=>s+d.upload,0),download=days.reduce((s,d)=>s+d.download,0);
      const split=(names,values)=>Object.fromEntries(names.map((name,i)=>[name,Math.floor((upload+download)*values[i]/100)]));
      return {days,paused:body.action==='pause',totals:{upload,download,
        apps:split(['Safari','Mail','Firefox','音乐','终端'],[48,24,16,8,3]),
        nodes:split(['香港 01 · 个人网络','东京 02 · 工作网络','直连'],[61,28,10]),
        subscriptions:split(['个人网络','工作网络','直连'],[61,28,10]),ports:split(['20001','20002'],[60,40])}};
    }
    case '/api/monitor': return body.action === 'groups'
      ? { active: true, source: 'personal', groups: { auto: 'personal-0' }, delays: {} }
      : { active: true, download: 120 * MB, upload: 4 * MB, memory: 62 * MB,
        failures:[{time:'10:24:12',network:'TCP',target:'updates.example.org:443',cause:'连接超时'}],
        connections: ['docs.example.org', 'cdn.example', 'sync.office.example', 'images.example.org', 'api.example.org'].map((host, i) => ({
          id: `connection-${i}`, host, ip: `192.0.2.${20 + i}`, port: 443, network: i===1?'UDP':'TCP',
          app:['Safari','Firefox','Mail','音乐','终端'][i],process:['Safari','firefox','Mail','Music','curl'][i],
          entry:body.scope==='ports'?'固定端口 :20001':i%2?'TUN':'系统代理 :10809',inferred:i===3,
          start:new Date(Date.parse(capturedAt)-(48+63*i)*1000).toISOString(),payload:i===2?'office.example':'',
          rule: i === 2 ? 'DOMAIN-SUFFIX' : 'MATCH', route: i === 2 ? ['DIRECT'] : ['香港 01', '亚洲线路'], download: (18 - i * 3) * MB, upload: (200 + i * 42) * 1024,
        })) };
    case '/api/rules': return { source: 'personal', overrides: ['DOMAIN-SUFFIX,team.example,全球线路'], rules };
    case '/api/diagnostics/exit': return { reports: [{ ip: '192.0.2.85', family: 4, asn: 64500, country:'HK', org: 'Example Network' }],
      rating: { ip: '192.0.2.85', value: 70, maximum: 90, rated: 1, deductions: ['数据中心 −20'], signals: ['数据中心'], sources: ['网络属性', '网段名单', '近期记录'] } };
    case '/api/diagnostics/services': return { services: [
      { name: 'Netflix', status: '片目可见', state: 'reachable', region: 'SG', detail: '无需登录即可查看该片目；这不能确认会员播放权益或其他片目的可用性。' },
      { name: 'ChatGPT', status: '入口可达', state: 'reachable', observed:{ip:'192.0.2.86',region:'JP'}, detail: '已识别服务官方公开页面，免登录检测完成；不代表地区、账号或付费功能全部可用。' },
      { name: 'Disney+', status: '地区限制', state: 'limited', detail: '服务返回了明确的地区限制；无需登录即可识别。' },
      { name: 'Claude', observed:{ip:'192.0.2.87',region:'TW'}, status: '入口可达', state: 'reachable', detail: '所选线路已连接到服务入口。' },
      { name: 'YouTube', status: '订阅页可见', state: 'reachable', region: 'HK', detail: '无需登录即可查看 YouTube Premium 页面；不代表账号可订阅或已获得会员权益。' },
      { name: 'Gemini', status: '入口可达', state: 'reachable', region:'US', detail: '已识别服务官方公开页面，免登录检测完成；不代表地区、账号或付费功能全部可用。' },
      ...['TikTok','GitHub'].map(name=>({name,status:'入口可达',state:'reachable',detail:'已识别服务官方公开页面，免登录检测完成；不代表地区、账号或付费功能全部可用。'})),
    ] };
    case '/api/validate': return { skipped: 0 };
    case '/api/update/preference': return { enabled: false };
    default: throw Error(`截图遇到未定义 API：${url}`);
  }
}

// 交互测试会自行改写 response() 里的节点、规则与显示语言。截图专用的快照独立创建，
// 两份数据都保留相同的 ID。英文仅提供英文示例名称，按钮、表头与动态状态交给应用自身翻译。
function media(language) {
  const label = (zh, en) => language === 'en' ? en : zh;
  const now = Date.parse(capturedAt);
  const clock = new Intl.DateTimeFormat('zh-CN',{timeZone:'Asia/Shanghai',hour12:false,hour:'2-digit',minute:'2-digit',second:'2-digit'});
  const sample = structuredClone(nodes);
  const citiesEn = ['Hong Kong', 'Tokyo', 'Singapore', 'Los Angeles', 'London', 'Frankfurt'];
  for (const [i,node] of sample.entries()) {
    node.name = label(node.name, citiesEn[i % 6] + (i < 6 ? ' 01' : ' 02'));
    // 短域名能让端口表格完整露出示例服务器，不涉及任何实际服务地址。
    node.server = node.server.replace('.personal.', '.a.').replace('.office.', '.b.');
    node.favorite = i % 6 < 3;
    if (node.enabled) node.firstDelayMs = node.delayMs * 3 + 17;
    else node.delayMs = null;
  }
  const personal = label('个人网络', 'Personal'), office = label('办公网络', 'Office');
  const labels = {
    default:label('默认出口','Default'), asia:label('亚洲线路','Asia'),
    global:label('全球线路','Global'), auto:label('自动选择','Auto select'),
  };
  const [provider, ads, work] = language === 'en'
    ? ['Asia Pacific','Ad filter','Work sites'] : ['亚太线路','广告过滤','办公站点'];
  const menu = groups.map(g => ({...g,name:labels[g.id]}));
  const [hk, jp, sg, us, uk, de] = sample.map(n => n.name);
  const original = [
    'DOMAIN-SUFFIX,office.example,DIRECT', 'DOMAIN-SUFFIX,cdn.example,' + labels.global,
    'RULE-SET,' + ads + ',REJECT', 'RULE-SET,' + work + ',' + labels.global,
    'GEOSITE,cn,DIRECT', 'GEOIP,CN,DIRECT', 'MATCH,' + labels.asia,
  ];
  const before = ['DOMAIN-SUFFIX,team.example,' + labels.asia, 'DOMAIN,api.example,' + labels.global];
  const edited = [...before,...original.slice(0,-1),'DST-PORT,853,DIRECT',original.at(-1)];
  const groupsYaml = [
    {name:labels.asia,type:'select',proxies:[hk,jp,sg]},
    {name:labels.global,type:'select',proxies:[us,uk,de]},
    {name:labels.auto,type:'url-test',proxies:[hk,jp,sg],use:[provider],url:'https://check.example/generate_204',interval:300,tolerance:50,lazy:false},
  ];
  // 在配置文件、编辑器、资源和规则预览之间复用名称。通过不含凭据的示例提供器声明节点，
  // 不把真实用户的导入链接、密钥或任何本地配置拼进演示 YAML。
  function document(section) {
    const yaml = require('js-yaml');
    const editor = {nodes:[hk,jp,sg,us,uk,de], providers:[provider], groups:groupsYaml.map(g=>g.name), incremental:true};
    if (section === 'file') return {revision:'file-v1',text:yaml.dump({
      mode:'rule',
      'proxy-providers':{[provider]:{type:'http',url:'https://personal.example/nodes',interval:3600}},
      'rule-providers':{
        [ads]:{type:'http',behavior:'domain',format:'mrs',url:'https://rules.example/ads.mrs',interval:86400},
        [work]:{type:'http',behavior:'classical',format:'yaml',url:'https://rules.example/work.yaml',interval:86400},
      },
      'proxy-groups':groupsYaml,rules:original,
    },{noRefs:true,lineWidth:-1})};
    if (section === 'rules') return {revision:'rules-v1',custom:true,text:edited.join('\n'),
      editor:{...editor,edges:[before.length,1],original}};
    if (section === 'proxy-groups') return {revision:'groups-v1',custom:false,editor,
      text:yaml.dump(groupsYaml,{noRefs:true})};
    throw Error('截图没有声明该订阅区块');
  }
  const advanced = {
    revision:'demo-v1',profiles:[],broken:{},blocked:{},
    links:{'personal-3':'office-2','office-2':'personal-0'},
    ports:{'office-1':{via:null,candidates:['personal-1'],selected:null}},
  };
  const scores = Object.fromEntries(sample.map(n => [n.id,{
    samples:24,lastMs:n.delayMs,lastAt:now-30000,meanMs:n.delayMs+2,jitterMs:n.enabled?4:7,
    successRate:n.id==='office-1'?23/24:1,streak:0,
  }]));
  const health = {
    minutes:30,notice:{latest:1,count:0},progress:{active:false,round:3,total:2,done:2,skipped:0},
    changes:[{id:1,port:20002,before:'198.51.100.52',after:'198.51.100.64',at:now-780000}],
    scores,apps:{ports:{20001:{Safari:5,Mail:2},20002:{Firefox:5}}},
    ports:Object.fromEntries(sample.filter(n=>n.enabled).map((n,i)=>[n.localPort,{
      id:n.id,exitId:n.id,listening:true,reading:{at:now-13000,round:3,addresses:[
        {ip:i?'198.51.100.64':'192.0.2.85',country:i?'JP':'HK',asn:64500+i},
      ]},
    }])),
  };
  const profileA = label('浏览器环境 A','Profile A'), profileB = label('浏览器环境 B','Profile B');
  const music = label('音乐','Music'), terminal = label('终端','Terminal');
  const meters = traffic();
  // 定时读取与首屏曲线引用同一个末次采样。切换系统配色时即使发生轮询，
  // 仪表盘也不会在最右侧突然跳回旧数据，连接详情和首页的速率显示保持一致。
  const series = Array.from({length:60},(_,i)=>({
    down:Math.round(4200000 + Math.sin(i/3)*1100000 + Math.cos(i/7)*600000),
    up:Math.round(165000 + Math.sin(i/5)*50000),
  }));
  Object.assign(meters.system,series.at(-1));
  meters.system.connections = 5;
  meters.usage.ports.apps = {[profileA]:45*MB,[profileB]:31*MB};
  meters.usage.system.apps = {Safari:68*MB,Firefox:26*MB,Mail:16*MB,[music]:8*MB,[terminal]:6*MB};
  // 采样时间、DNS 记录和流量使用同一基准，避免出现“尚未开始的连接”或无关查询。
  const sessions = response('/api/monitor',{action:'list'}).connections.map((r,i)=>({
    ...r,app:['Safari','Firefox','Mail',music,terminal][i],
    entry:i%2?'TUN':'系统代理 :7890',exitId:i===2?null:i===1||i===4?'personal-3':'personal-0',
    firstSeen:Date.parse(r.start)+428,lastSeen:now-185,
    rule:i===2||i===1?'DOMAIN-SUFFIX':i===4?'DOMAIN':'MATCH',
    payload:i===2?'office.example':i===1?'cdn.example':i===4?'api.example':'',
    route:i===2?['DIRECT']:i===1||i===4?[us,labels.global]:[hk,labels.asia],
  }));
  function read(url,body = {},platform) {
    if (url === '/api/diagnostics/services') {
      const data = response(url,body,platform);
      // 仅用于中英文官网截图，模拟同一个分流入口下各服务回报不同的地区。
      Object.assign(data.services.find(row=>row.name==='Disney+'),{
        status:'入口可达', state:'reachable', region:'HK',
        detail:'已识别服务官方公开页面，免登录检测完成；不代表地区、账号或付费功能全部可用。'
      });
      return data;
    }
    if (url === '/api/state') {
      const data = state(platform);
      // 官网示例只共享系统入口。多端口仍通过本机回环地址使用。
      data.systemEntry = {port:7890,lanIp:platform === 'macos'?'192.168.1.24':null};
      data.cores.target = platform === 'windows' ? 'windows-amd64' : 'darwin-arm64';
      data.display = {language,dashboard:[]};
      data.nodes = sample;
      data.advanced = advanced;
      data.portsHealth = {checkedSeconds:2,fresh:true,events:{}};
      data.exitChanges = health.notice;
      data.settings.network.dnsLog = true;
      data.portInfo = {20001:{note:profileA,tags:[label('个人','Home')]},20002:{note:profileB,tags:[label('办公','Work')]}};
      data.subscriptions[0].name = personal;
      data.subscriptions[1].name = office;
      data.subscriptions[0].assets.forEach((asset,i)=>{asset.name=[provider,ads,work][i]});
      data.subscriptions[0].assets[0].count = 6;
      data.catalog = {...data.catalog,groups:menu,rules:edited.length};
      return data;
    }
    if (url === '/api/subscriptions/document') return document(body.section);
    if (url === '/api/rules') return {source:'personal',overrides:[],rules:edited};
    if (url === '/api/traffic') return meters;
    if (url === '/api/ports/health' && body.action === 'list') return health;
    if (url === '/api/advanced') {
      if (body.action === 'list') return advanced;
      if (body.action === 'test' && body.route?.owner === 'personal-3')
        return {delays:{'personal-0':42,'office-2':99,'personal-3':188}};
      throw Error('截图只允许读取和模拟预设链路测试');
    }
    if (url === '/api/history') {
      const data = response(url,body,platform);
      // 排名标签本身是用户数据，应用不会翻译。为两种语言都保留一致的节点和订阅名称。
      const labels = {
        apps:['Safari','Mail','Firefox',music,terminal],
        nodes:[hk + ' · ' + personal,sample[7].name + ' · ' + office,label('直连','Direct')],
        subscriptions:[personal,office,label('直连','Direct')],
      };
      for (const [field,names] of Object.entries(labels)) {
        const values = Object.values(data.totals[field]);
        data.totals[field] = Object.fromEntries(names.map((key,i)=>[key,values[i]]));
      }
      return data;
    }
    if (url === '/api/monitor' && body.action === 'dns') return {rows:sessions.map((r,i)=>{
      const at = Date.parse(r.start)-106;
      return {at,time:clock.format(at),host:r.host,kind:'A',addresses:[r.ip],server:'dns.example',ms:16+3*i};
    })};
    if (url === '/api/monitor' && body.action === 'list') {
      const data = response(url,body,platform);
      Object.assign(data,{up:meters.system.up,down:meters.system.down});
      data.connections = body.scope === 'ports'
        ? sessions.map(r=>({...r,inbound:20001,entry:'固定端口 :20001',exitId:'personal-0',route:[hk]})) : sessions;
      data.failures[0].at = now-228000;
      data.failures[0].id = 'failure-1';
      data.ended = [{...sessions[0],id:'ended-1',host:'art.example',start:new Date(now-85000).toISOString(),
        firstSeen:now-84005,lastSeen:now-80100,endedBy:now-79700}];
      return data;
    }
    if (url === '/api/logs') {
      // 日志正文由客户端原样显示。英文使用内核产生的英文提示，不把中文日志伪装成翻译结果。
      if (language === 'en') return {logs:[
        '10:17:12 [mihomo] warning "connect error: network is unreachable"',
        '10:17:19 [mihomo] warning "connect error: i/o timeout"',
        '10:24:12 [mihomo] warning "connect error: context deadline exceeded"',
      ]};
      return {logs:[
        '10:24:05 [连接] Safari → 固定端口 :20001 → 香港 01 · 目标端口 443',
        '10:25:06 [连接] Firefox → 固定端口 :20002 → 东京 02 · 目标端口 443',
        '10:25:54 [连接] Mail → 系统代理 :7890 → 直连 · 目标端口 443',
        '10:26:09 [连接] 音乐（推断） → TUN → 亚洲线路 → 香港 01 · 目标端口 443',
        '10:27:12 [连接] Safari → 系统代理 :7890 → 亚洲线路 → 香港 01 · 目标端口 443',
      ]};
    }
    return response(url,body,platform);
  }
  return {read,traffic:meters,series};
}
module.exports = { version, capturedAt, nodes, response, traffic, media };
