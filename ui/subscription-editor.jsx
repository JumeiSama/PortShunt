import React, { useState, useMemo, useRef, useLayoutEffect, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { GlassTabs } from '@/components/liquid-glass/glass-tabs';
import { GlassButton } from '@/components/liquid-glass/glass-button';
import { load, dump, CORE_SCHEMA } from 'js-yaml';
import { ManagementNav, NetworkOptions, EffectiveView, VersionList, ReviewContent } from './profile-controls';
import {
  X,
  Plus,
  Trash2,
  ArrowRight,
  ArrowUp,
  ArrowDown,
  ArrowUpToLine,
  ArrowDownToLine,
  ChevronDown,
  ChevronRight,
  ChevronsUpDown,
  Check,
  Ellipsis,
  Search,
  Undo2,
  FileCode2,
  Rows3,
  Layers3,
  Copy,
  CodeXml,
  GripVertical,
  Settings2,
  Clock3,
  ShieldCheck,
  Route,
  Monitor,
  Download,
  Info,
  FolderSync,
  CornerDownRight,
  RefreshCcw,
  CircleAlert,
  LockKeyhole,
  Shuffle,
  Waypoints,
  MousePointer2,
  Library,
  GitFork,
  Activity,
  ChevronUp,
} from 'lucide-react';

let serial = 0;
const uid = () => ++serial;
const kinds = {
  select: '手动选择',
  'url-test': '自动测速',
  fallback: '故障转移',
  'load-balance': '负载均衡',
};
const glyph = { select: MousePointer2, 'url-test': Activity, fallback: GitFork, 'load-balance': Shuffle };
const builtins = ['DIRECT', 'REJECT', 'REJECT-DROP'];
const types = {
  DOMAIN: '完整域名',
  'DOMAIN-SUFFIX': '域名后缀',
  'DOMAIN-KEYWORD': '域名关键词',
  'PROCESS-NAME': '进程名称',
  'PROCESS-PATH': '进程路径',
  'IP-CIDR': 'IPv4 网段',
  'IP-CIDR6': 'IPv6 网段',
  GEOIP: 'IP 所属地区',
  GEOSITE: '域名集合',
  'RULE-SET': '规则集',
  'DST-PORT': '目标端口',
  'SRC-IP-CIDR': '来源网段',
  'SRC-PORT': '来源端口',
  NETWORK: '网络协议',
  MATCH: '兜底规则',
};
const examples = {
  DOMAIN: 'www.example.com',
  'DOMAIN-SUFFIX': 'example.com',
  'DOMAIN-KEYWORD': 'example',
  'PROCESS-NAME': 'Safari',
  'PROCESS-PATH': '/Applications/Safari.app/Contents/MacOS/Safari',
  'IP-CIDR': '192.168.0.0/16',
  'IP-CIDR6': 'fc00::/7',
  GEOIP: 'CN',
  GEOSITE: 'cn',
  'RULE-SET': 'work',
  'DST-PORT': '443',
  'SRC-IP-CIDR': '10.0.0.0/8',
  'SRC-PORT': '8080',
  NETWORK: 'tcp',
};
const bandNames = { head: '前置', base: '订阅', tail: '后置', last: '兜底' };
const routes = {
  system: ['跟随系统', Monitor, '使用系统或环境代理。未设置代理或命中例外时直连。'],
  direct: ['直连', ArrowRight, '跳过系统和环境代理。TUN 或 VPN 仍可能接管流量。'],
  proxy: ['仅用代理', Waypoints, '没有可用的 HTTP 或 HTTPS 代理时停止下载。'],
};
// 与核心默认探测地址一致。用户修改后的值只写入当前组，不从这里发请求。
const probe = 'https://www.gstatic.com/generate_204';
function decodeRule(line, band = 'base') {
  const [kind, ...rest] = line
    .trim()
    .replace(/^-\s+/, '')
    .split(',')
    .map((s) => s.trim());
  const type = kind === 'FINAL' ? 'MATCH' : kind;
  const value = type === 'MATCH' ? '' : rest.shift() || '';
  // 无法在表单中无损表示的复杂规则保留原行，以免切换模式后损失参数。
  if (
    !Object.prototype.hasOwnProperty.call(types, type) ||
    rest.length > 2 ||
    (rest.length === 2 && rest[1] !== 'no-resolve')
  )
    return { id: uid(), type, raw: line, value: line, target: '', band };
  return {
    id: uid(),
    type,
    value,
    target: rest[0] || '',
    noResolve: rest[1] === 'no-resolve',
    band: type === 'MATCH' ? 'last' : band,
  };
}
const ruleText = (r) =>
  r.raw ||
  [r.type, r.type === 'MATCH' ? null : r.value, r.target, r.noResolve ? 'no-resolve' : null]
    .filter((it) => it !== null)
    .join(',');
const groupItem = (item, band = 'base') => ({ id: uid(), band, ...item });
// 表单不认识的键随原组保留，不删除订阅方设置的 false、空数组或扩展选项。
function groupConfig({ id, band, ...g }) {
  return g;
}
const sectionText = (key, rows) =>
  key === 'rules'
    ? rows.map(ruleText).join('\n')
    : dump(rows.map(groupConfig), { lineWidth: -1, noRefs: true });
const tabs = [
  ['info', '基本信息', Settings2],
  ['file', '配置文件', FileCode2],
  ['rules', '规则', Route],
  ['groups', '代理组', Layers3],
  ['manage', '管理', ShieldCheck],
];
const icon = (Icon, props = {}) => <Icon size={16} strokeWidth={1.65} aria-hidden="true" {...props} />;
const same = (a, b) => a === b || (typeof a === 'object' && JSON.stringify(a) === JSON.stringify(b));
const ipType = (t) => ['IP-CIDR', 'IP-CIDR6', 'GEOIP', 'SRC-IP-CIDR'].includes(t);
function isURL(v) {
  try {
    return ['http:', 'https:'].includes(new URL(v).protocol);
  } catch {
    return false;
  }
}
function issue(key, row, env) {
  if (key === 'info')
    return !row.name.trim()
      ? '请输入订阅名称'
      : row.url && !isURL(row.url)
        ? '请输入有效的 HTTP 或 HTTPS 链接'
        : '';
  if (key === 'rules') {
    if (row.raw) return '';
    const v = (row.value || '').trim();
    if (row.type !== 'MATCH' && !v) return '请填写匹配内容';
    if (v.includes(',')) return '匹配内容不能包含逗号';
    if (['DOMAIN', 'DOMAIN-SUFFIX'].includes(row.type) && /[\s/:]/.test(v))
      return '请只填域名，去掉协议、空格和路径';
    if (row.type.endsWith('PORT') && /^\d+$/.test(v) && (+v > 65535 || +v < 1))
      return '请输入 1 到 65535 之间的端口';
    if (row.type.includes('CIDR') && !/^[^\/ ]+\/\d{1,3}$/.test(v))
      return '请填写带掩码的网段，如 ' + examples[row.type];
    if (row.type === 'NETWORK' && !['tcp', 'udp'].includes(v.toLowerCase())) return '请输入 tcp 或 udp';
    if (row.target?.includes(',')) return '规则中的策略名称不能包含逗号';
    if (!row.target) return '请选择代理策略';
    return '';
  }
  const name = typeof row.name === 'string' ? row.name.trim() : '';
  if (!name) return '请填写组名';
  if (
    builtins.includes(name) ||
    env.nodes.includes(name) ||
    env.groups.some((g) => g.id !== row.id && g.name === name)
  )
    return '组名与已有代理组、节点或内置策略重复';
  if (!Object.keys(kinds).includes(row.type)) return '请选择支持的代理组类型';
  if (
    !row.proxies?.length &&
    !row.use?.length &&
    !['include-all', 'include-all-proxies', 'include-all-providers'].some((k) => row[k])
  )
    return '请至少选一个成员或代理集合';
  if (row.url && !isURL(row.url)) return '请检查健康检查地址';
  if (
    ['interval', 'timeout', 'tolerance'].some(
      (k) => row[k] != null && (!Number.isInteger(+row[k]) || +row[k] < (k === 'tolerance' ? 0 : 1)),
    )
  )
    return '请检查间隔、超时和延迟容差';
  // 只遍历组之间的引用。已检查的节点可共享，路径中的节点再次出现才是环。
  const graph = new Map(env.groups.map((g) => [g.name, g.proxies || []]));
  graph.set(name, row.proxies || []);
  const seen = new Set();
  const stack = [...(row.proxies || [])];
  while (stack.length) {
    const member = stack.pop();
    if (member === name) return '该选择会让代理组循环引用';
    if (seen.has(member)) continue;
    seen.add(member);
    for (const target of graph.get(member) || []) stack.push(target);
  }
  return '';
}

function Tool({ label, children, action, kind = '', ...rest }) {
  return (
    <button
      type="button"
      className={'tool ' + kind}
      title={label}
      aria-label={label}
      onClick={action}
      {...rest}
    >
      {children}
    </button>
  );
}
function Glass({ children, primary = false, extra = '', ...props }) {
  return (
    <GlassButton
      type="button"
      material="tinted"
      size="md"
      tempo="quick"
      className={'gl ' + (primary ? 'primary ' : '') + extra}
      {...props}
    >
      {children}
    </GlassButton>
  );
}
function Select({ label, items, value, onChange }) {
  return (
    <div className="select">
      <select aria-label={label} value={value} onChange={(e) => onChange(e.target.value)}>
        {items.map(([v, l]) => (
          <option key={v} value={v} translate={label === '代理策略' && v === l ? 'no' : undefined}>
            {l}
          </option>
        ))}
      </select>
      {icon(ChevronsUpDown)}
    </div>
  );
}
function Field({ title, help, children, extra = '' }) {
  return (
    <label className={'field ' + extra}>
      <span className="label">{title}</span>
      {children}
      {help && <small>{help}</small>}
    </label>
  );
}
function ErrorText({ text }) {
  return (
    text && (
      <div role="alert" className="error">
        {icon(CircleAlert)}
        {text}
      </div>
    )
  );
}
function Finder({ value, onChange, label }) {
  return (
    <label className="finder">
      {icon(Search)}
      <input
        aria-label={label}
        placeholder={label}
        type="search"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
      {value && (
        <Tool label="清除搜索" action={() => onChange('')}>
          {icon(X)}
        </Tool>
      )}
    </label>
  );
}
function InfoPage({ data, set, local, save }) {
  const [show, setShow] = useState(!!data.url);
  return (
    <div
      className="infoPage"
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target.tagName === 'INPUT' && !e.nativeEvent.isComposing) {
          e.preventDefault();
          save();
        }
      }}
    >
      <Field title="订阅名称">
        <input
          id="renameInput"
          maxLength={80}
          autoComplete="off"
          value={data.name}
          onChange={(e) => set({ ...data, name: e.target.value })}
        />
      </Field>
      {!local && (
        <>
          <div className="infoLine">
            <div className="label">订阅链接</div>
            <div>
              {!show ? (
                <div className="mask">
                  {icon(LockKeyhole)}
                  <span>{data.host || '远程订阅'}</span>
                  <span className="secret">/ ••••••••••••</span>
                  <button className="textAct" onClick={() => setShow(true)}>
                    更换链接
                  </button>
                </div>
              ) : (
                <div className="inline">
                  <input
                    id="editUrl"
                    aria-label="新订阅链接"
                    type="url"
                    autoComplete="off"
                    spellCheck={false}
                    autoFocus
                    placeholder="https://…  留空保留原链接"
                    value={data.url}
                    onChange={(e) => set({ ...data, url: e.target.value })}
                  />
                  <button
                    className="textAct"
                    onClick={() => {
                      set({ ...data, url: '' });
                      setShow(false);
                    }}
                  >
                    保留原链接
                  </button>
                </div>
              )}
              <small>新链接下载并解析成功后，才会替换当前订阅。</small>
            </div>
          </div>
          <div className="infoLine routeLine">
            <div className="label">下载路线</div>
            <div>
              <div id="editRoute" className="choices" role="group" aria-label="下载路线">
                {Object.entries(routes).map(([v, [title, Icon]]) => (
                  <button
                    key={v}
                    type="button"
                    aria-pressed={data.route === v}
                    onClick={() => set({ ...data, route: v })}
                  >
                    {icon(Icon)}
                    {title}
                    {data.route === v && icon(Check, { className: 'endCheck' })}
                  </button>
                ))}
              </div>
              <small>{routes[data.route][2]} 单独修改路线会在下次刷新时生效。</small>
            </div>
          </div>
        </>
      )}
    </div>
  );
}

// 光标和选择始终由浏览器维护。背景的行号、语法着色只负责显示，避免编辑中文时重建输入节点。
function CodeEditor({ value, change, label, readOnly = false }) {
  const box = useRef(),
    paint = useRef(),
    number = useRef();
  const [where, setWhere] = useState([1, 1]);
  const lines = useMemo(() => value.split('\n'), [value]);
  // 数万行订阅按纯文本编辑，不创建同等数量的 DOM 节点或逐行标签。
  const plain = lines.length > 1600 || value.length > 160000;
  function sync() {
    const el = box.current;
    if (paint.current)
      paint.current.style.transform = 'translate(' + -el.scrollLeft + 'px,' + -el.scrollTop + 'px)';
    if (number.current) number.current.style.transform = 'translateY(' + -el.scrollTop + 'px)';
  }
  useLayoutEffect(sync, [value]);
  function locate() {
    const el = box.current,
      before = el.value.slice(0, el.selectionStart).split('\n');
    setWhere([before.length, before[before.length - 1].length + 1]);
  }
  return (
    <div className="codeBox">
      <div className="codeInner">
        {!plain && (
          <div className="gutter" aria-hidden="true">
            <div ref={number}>
              {lines.map((s, i) => (
                <div key={i} className={i + 1 === where[0] ? 'lineHere' : ''}>
                  {i + 1}
                </div>
              ))}
            </div>
          </div>
        )}
        <div className="source">
          {!plain && (
            <pre ref={paint} aria-hidden="true">
              {lines.map((s, i) => (
                <div key={i} className={i + 1 === where[0] ? 'lineHere' : ''}>
                  {s.startsWith('#') ? (
                    <span className="comment">{s}</span>
                  ) : (
                    (s || ' ')
                      .split(
                        /(\b[\w-]+:(?=\s|$)|\b(?:true|false|\d+|DIRECT|REJECT|MATCH)\b|(?:DOMAIN|IP-CIDR|PROCESS-NAME|GEOIP)[-A-Z]*|https?:\/\/[^\s,}]+)/g,
                      )
                      .map((word, j) =>
                        j % 2 === 0 ? (
                          word
                        ) : (
                          <span
                            key={j}
                            className={
                              word.endsWith(':') || types[word]
                                ? 'keyword'
                                : word.startsWith('http')
                                  ? 'comment'
                                  : 'literal'
                            }
                          >
                            {word}
                          </span>
                        ),
                      )
                  )}
                </div>
              ))}
            </pre>
          )}
          <textarea
            className={plain ? 'plain' : ''}
            id={readOnly ? 'effectiveYaml' : 'subText'}
            readOnly={readOnly}
            ref={box}
            aria-label={label}
            wrap="off"
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
            value={value}
            onScroll={sync}
            onSelect={locate}
            onChange={(e) => change?.(e.target.value)}
          />
        </div>
      </div>
      <div className="codeStatus">
        <span>
          {lines.length + ' 行' + (plain ? ' · 大文件纯文本' : '')}
        </span>
        <span>
          {'行 ' + where[0] + '，列 ' + where[1]}
        </span>
        <span>UTF-8</span>
      </div>
    </div>
  );
}
function SourcePage({ file, change, advanced, back, isRule, name, local, recovered }) {
  const [more, setMore] = useState(false);
  return (
    <section className="sourcePage">
      <div className="sourceBar">
        <h2>
          {icon(FileCode2)}
          {advanced ? (isRule ? '规则原文' : '代理组 YAML') : name + ' · 主文件'}
        </h2>
        {advanced ? (
          <button className="subtle" onClick={back}>
            {icon(Rows3)}返回表单
          </button>
        ) : (
          <button className="subtle" aria-expanded={more} onClick={() => setMore(!more)}>
            {icon(Info)}
            {more ? '收起说明' : '文件说明'}
            {icon(more ? ChevronUp : ChevronDown)}
          </button>
        )}
      </div>
      {more && <p className="detail">单独保存的规则和代理组优先生效。文件可能含密钥，请勿分享。</p>}
      <CodeEditor value={file} change={change} label={advanced ? '高级编辑' : '配置文件内容'} />
      <div className="note">
        {icon(advanced ? Info : Clock3)}
        {advanced ? (
          isRule ? (
            '每行一条规则，从上到下匹配。'
          ) : (
            '使用 YAML 列表。返回表单时会检查组名和成员。'
          )
        ) : (
          <span>
            {recovered && <>从本地重建，原注释和部分选项可能缺失。{' '}</>}
            文件可能含密钥，请勿分享。
            {!local && <>{' '}保存文件会暂停定时刷新，手动刷新可恢复。</>}
          </span>
        )}
      </div>
    </section>
  );
}

function Layer({ title, children, close, extra = '' }) {
  const ref = useRef();
  useLayoutEffect(() => {
    const d = ref.current;
    d.showModal();
    return () => d.close();
  }, []);
  return (
    <dialog
      ref={ref}
      className={'mini ' + extra}
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        e.stopPropagation();
        close();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      <div className="miniBody">
        <div className="inline">
          <h2>{title}</h2>
          <Tool label="关闭此面板" action={close}>
            {icon(X)}
          </Tool>
        </div>
        {children}
      </div>
    </dialog>
  );
}
// 选择器先保留局部草稿，确认后一次性更新成员，关闭或按 Esc 都不会留下选到一半的列表。
function MemberPicker({ data, env, apply, close }) {
  const [proxies, setProxy] = useState(data.proxies || []),
    [use, setUse] = useState(data.use || []),
    [q, setQ] = useState('');
  const [tab, setTab] = useState('节点'),
    [err, setErr] = useState('');
  const lists = {
    节点: [...new Set([...env.nodes, ...builtins])],
    代理组: env.groups.filter((x) => x.id !== data.id).map((x) => x.name),
    代理集合: env.providers,
  };
  const list = tab === '代理集合' ? use : proxies,
    setList = tab === '代理集合' ? setUse : setProxy;
  const filtered = lists[tab].filter((it) => it.toLowerCase().includes(q.toLowerCase()));
  return (
    <Layer title="选择成员" close={close} extra="pick">
      <Finder label="搜索名称" value={q} onChange={setQ} />
      <div className="pickTabs">
        {Object.keys(lists).map((k) => (
          <button
            key={k}
            aria-pressed={tab === k}
            onClick={() => {
              setTab(k);
              setQ('');
            }}
          >
            {k}
          </button>
        ))}
      </div>
      <div className="pickList">
        {filtered.map((it) => (
          <label key={it}>
            <input
              type="checkbox"
              checked={list.includes(it)}
              onChange={(e) => {
                setList(e.target.checked ? [...list, it] : list.filter((v) => v !== it));
                setErr('');
              }}
            />
            {it}
          </label>
        ))}
        {!filtered.length && <p>没有找到匹配的成员</p>}
      </div>
      <ErrorText text={err} />
      <div className="miniActions">
        <small>
          {'已选 ' + proxies.length + ' 个成员，' + use.length + ' 个集合'}
        </small>
        <Glass onClick={close}>取消</Glass>
        <Glass
          primary
          onClick={() => {
            const next = { ...data, proxies, use };
            const fail = issue('groups', next, env);
            if (fail.includes('循环')) setErr(fail);
            else apply({ proxies, use });
          }}
        >
          完成
        </Glass>
      </div>
    </Layer>
  );
}
function GroupFields({ row, update, env }) {
  const [choose, setChoose] = useState(false),
    [open, setOpen] = useState(row.type !== 'select');

  const members = [...(row.proxies || []), ...(row.use || [])];
  const autoMembers = Object.entries({
    'include-all': '全部节点与集合',
    'include-all-proxies': '全部节点',
    'include-all-providers': '全部集合',
  }).filter(([k]) => row[k]);
  function typeChange(type) {
    const v = { type };
    if (type !== 'select') {
      v.url = row.url || probe;
      v.interval = row.interval || 300;
    }
    if (type === 'load-balance') v.strategy = 'round-robin';
    else v.strategy = undefined;
    v.tolerance = type === 'url-test' ? (row.tolerance ?? 50) : undefined;
    setOpen(type !== 'select');
    update(v);
  }
  function num(label, k, unit, placeholder) {
    return (
      <Field title={label}>
        <span className="unit">
          <input
            aria-label={label}
            type="number"
            min={k === 'tolerance' ? 0 : 1}
            value={row[k] ?? ''}
            onChange={(e) => update({ [k]: e.target.value === '' ? undefined : +e.target.value })}
            placeholder={placeholder}
          />
          <span>{unit}</span>
        </span>
      </Field>
    );
  }
  return (
    <>
      <div className="two">
        <Field title="组名">
          <input placeholder="填写组名" value={row.name} onChange={(e) => update({ name: e.target.value })} />
        </Field>
        <Field title="代理组类型">
          <Select label="代理组类型" items={Object.entries(kinds)} value={row.type} onChange={typeChange} />
        </Field>
      </div>
      <div className="memberBlock">
        <div className="inline">
          <div className="label">
            代理与集合 <span className="muted">{autoMembers.length ? '自动引入' : members.length}</span>
          </div>
          <button className="textAct" onClick={() => setChoose(true)}>
            {icon(Plus)}选择成员
          </button>
        </div>
        <div className="memberTokens">
          {autoMembers.map(([k, v]) => (
            <button key={k} aria-label={'移除 ' + v} onClick={() => update({ [k]: false })}>
              {icon(Library)}
              {v}
              {icon(X)}
            </button>
          ))}
          {members.length || autoMembers.length ? (
            members.map((m, i) => {
              const k = i < (row.proxies || []).length ? 'proxies' : 'use';
              return (
                <button
                  key={k + m + i}
                  title={'移除 ' + m}
                  aria-label={'移除 ' + m}
                  onClick={() => update({ [k]: row[k].filter((x) => x !== m) })}
                >
                  {k === 'use' && icon(Library)}
                  <span>{m}</span>
                  {icon(X)}
                </button>
              );
            })
          ) : (
            <button className="emptyMember" onClick={() => setChoose(true)}>
              选择节点、代理组或代理集合
            </button>
          )}
        </div>
        {choose && (
          <MemberPicker
            data={row}
            env={env}
            close={() => setChoose(false)}
            apply={(v) => {
              update(v);
              setChoose(false);
            }}
          />
        )}
      </div>
      {row.type === 'load-balance' && (
        <Field title="均衡策略">
          <Select
            label="均衡策略"
            items={Object.entries({
              'round-robin': '轮询',
              'consistent-hashing': '一致性哈希',
              'sticky-sessions': '会话保持',
            })}
            value={row.strategy || 'round-robin'}
            onChange={(strategy) => update({ strategy })}
          />
        </Field>
      )}
      <div className="fold">
        <button className="foldTitle" aria-expanded={open} onClick={() => setOpen(!open)}>
          {icon(open ? ChevronDown : ChevronRight)}
          {open ? '健康检查地址' : '健康检查'}
          {!open && <span>{row.url ? (row.interval ?? 300) + ' 秒' : '可选'}</span>}
        </button>
        {open && (
          <div className="formstack">
            <input
              aria-label="测试地址"
              value={row.url || ''}
              placeholder={probe}
              onChange={(e) => update({ url: e.target.value || undefined })}
            />
            <div className="two">
              {num('检查间隔', 'interval', '秒', '300')}
              {row.type === 'url-test'
                ? num('延迟容差', 'tolerance', '毫秒', '50')
                : num('超时', 'timeout', '毫秒', '5000')}
            </div>
          </div>
        )}
      </div>
      <details className="fold">
        <summary>{icon(ChevronRight)}更多设置</summary>
        <div className="formstack">
          <div className="two">
            {row.type === 'url-test' && num('超时', 'timeout', '毫秒', '5000')}
            <Field title="期望状态码">
              <input
                value={row['expected-status'] || ''}
                placeholder="*"
                onChange={(e) => update({ 'expected-status': e.target.value })}
              />
            </Field>
          </div>
          <Field title="代理组图标">
            <input
              placeholder="图标 URL"
              value={row.icon || ''}
              onChange={(e) => update({ icon: e.target.value })}
            />
          </Field>
          <label className="check">
            <input
              type="checkbox"
              checked={!!row['disable-udp']}
              onChange={(e) => update({ 'disable-udp': e.target.checked })}
            />
            禁用 UDP
          </label>
        </div>
      </details>
    </>
  );
}
function RuleFields({ row, update, env, advanced }) {
  const opts = [
    ...new Set([
      ...env.groups.map((g) => g.name),
      ...builtins,
      ...env.nodes,
      ...(row.target ? [row.target] : []),
    ]),
  ];
  if (row.raw)
    return (
      <div className="raw">
        <p>此规则带有复合条件，请在高级模式中编辑。</p>
        <code>{row.raw}</code>
        <button className="subtle" onClick={advanced}>
          打开高级编辑
        </button>
      </div>
    );
  return (
    <>
      <Field title="规则类型">
        <Select
          label="规则类型"
          value={row.type}
          items={Object.entries(types)
            .filter(([v]) => v !== 'MATCH' || row.type === 'MATCH' || !env.hasLast)
            .map(([v, t]) => [v, t + '  ·  ' + v])}
          onChange={(v) => update({ type: v, noResolve: false, value: v === 'MATCH' ? '' : row.value })}
        />
      </Field>
      {row.type !== 'MATCH' && (
        <Field title="匹配内容">
          <input
            value={row.value}
            autoCorrect="off"
            spellCheck="false"
            placeholder={examples[row.type]}
            onChange={(e) => update({ value: e.target.value })}
          />
        </Field>
      )}
      <Field title="代理策略">
        <Select
          label="代理策略"
          value={row.target}
          items={opts.map((v) => [
            v,
            v === 'DIRECT' ? '直连 · DIRECT' : v === 'REJECT' ? '拒绝 · REJECT' : v,
          ])}
          onChange={(target) => update({ target })}
        />
      </Field>
      {ipType(row.type) && (
        <label className="check">
          <input
            type="checkbox"
            checked={!!row.noResolve}
            onChange={(e) => update({ noResolve: e.target.checked })}
          />
          不解析域名（no-resolve）
        </label>
      )}
      <div className="pathView">
        <div className="label">分流预览</div>
        <div className="pathBody">
          <svg width="32" height="56" viewBox="0 0 32 56" fill="none" aria-hidden="true">
            <path d="M7 11V51" stroke="currentColor" opacity=".45" strokeDasharray="3 4" strokeWidth="1.6" />
            <path
              d="M7 11C7 31 7 43 26 43M21 38L26 43 21 48"
              stroke="var(--blue)"
              strokeLinecap="round"
              strokeLinejoin="round"
              strokeWidth="1.8"
            />
            <circle cx="7" cy="11" r="4" fill="var(--surface)" stroke="var(--blue)" strokeWidth="2" />
          </svg>
          <div className="pathLabels">
            <span title={row.value}>
              {row.type === 'MATCH' ? '未命中其他规则的流量' : row.value || examples[row.type]}
              {row.type === 'DOMAIN-SUFFIX' && row.value && <small>及其子域名</small>}
            </span>
            <strong>{row.target || '选择策略'}</strong>
          </div>
        </div>
      </div>
    </>
  );
}

function Workspace({ section, rows, env, change, selected, select, openCode, onRemove }) {
  const rule = section === 'rules',
    subject = rule ? '规则' : '代理组';
  const [q, query] = useState(''),
    [menu, setMenu] = useState(null),
    [over, setOver] = useState(null);
  const [fresh, setFresh] = useState(null),
    [error, setError] = useState('');
  const form = useRef(),
    list = useRef(),
    trigger = useRef(),
    pop = useRef(),
    previous = useRef();
  // 新建时直接展示一条草稿，便于看到它放在哪里。取消新建只移除本行，不丢弃同页的其他改动。
  function stopAdding() {
    const kept = rows.filter((r) => r.id !== fresh);
    change(kept);
    select(previous.current ?? kept[0]?.id);
    setFresh(null);
    setError('');
  }
  const row = rows.find((r) => r.id === selected) || rows[0];
  const active = row?.id;
  const ix = rows.indexOf(row);
  const matches = useMemo(
    () =>
      rows.filter((r) =>
        (rule
          ? ruleText(r)
          : [r.name, kinds[r.type], r.type, ...(r.proxies || []), ...(r.use || [])].join(' ')
        )
          .toLowerCase()
          .includes(q.toLowerCase().trim()),
      ),
    [rows, q, rule],
  );
  // 每次仅创建一个分页的行控件。序号和拖拽使用原始 ID，与筛选、分页解耦。
  const [page, setPage] = useState(0),
    limit = 80;
  const pages = Math.max(1, Math.ceil(matches.length / limit)),
    current = Math.min(page, pages - 1);
  const filtered = matches.slice(current * limit, (current + 1) * limit);
  const indexOf = useMemo(() => new Map(rows.map((r, i) => [r.id, i])), [rows]);
  useLayoutEffect(() => {
    setPage(0);
    list.current?.scrollTo(0, 0);
  }, [q]);
  useLayoutEffect(() => {
    const at = matches.findIndex((r) => r.id === active);
    if (at >= 0) setPage(Math.floor(at / limit));
  }, [active]);
  const last = rows.find((r) => r.band === 'last'),
    normal = rows.filter((r) => r !== last);
  useLayoutEffect(() => {
    setError('');
    if (form.current) form.current.scrollTop = 0;
    if (active)
      list.current?.querySelector('[data-row="' + active + '"]')?.scrollIntoView({ block: 'nearest' });
  }, [active, current]);
  useEffect(() => {
    if (!menu) return;
    const quit = (e) => {
      if (!pop.current?.contains(e.target) && !trigger.current?.contains(e.target)) setMenu(null);
    };
    const keys = (e) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setMenu(null);
        trigger.current?.focus();
      }
    };
    document.addEventListener('pointerdown', quit, true);
    document.addEventListener('keydown', keys, true);
    pop.current?.querySelector('button:not([disabled])')?.focus({ preventScroll: true });
    return () => {
      document.removeEventListener('pointerdown', quit, true);
      document.removeEventListener('keydown', keys, true);
    };
  }, [menu]);
  function update(values) {
    setError('');
    let next = rows.map((r) => (r.id === active ? { ...r, ...values } : r));
    if (values.type === 'MATCH') {
      const item = next.splice(ix, 1)[0];
      next.push({ ...item, band: 'last' });
    } else if (values.type && row.band === 'last') next[ix].band = 'tail';
    change(next);
  }
  function add(copy) {
    const fail = row && issue(section, row, env);
    if (fail) {
      setError(fail);
      form.current.scrollTop = 0;
      return;
    }
    const n = copy
      ? { ...copy, id: uid(), band: 'head', ...(!rule ? { name: copy.name + ' 副本' } : {}) }
      : rule
        ? decodeRule('DOMAIN-SUFFIX,,DIRECT', 'head')
        : groupItem({ name: '', type: 'select', proxies: [] }, 'head');
    previous.current = active;
    setFresh(n.id);
    query('');
    change([n, ...rows]);
    select(n.id);
    requestAnimationFrame(() => form.current?.querySelector('input')?.focus());
  }
  // 用行 ID 定位，避免在搜索结果中把第 N 条按原列表的第 N 条改掉。MATCH 始终在末尾。
  function move(item, where) {
    if (item.band === 'last') return;
    const next = normal.filter((v) => v.id !== item.id);
    let at, band;
    if (where === 'head') {
      at = 0;
      band = 'head';
    } else if (where === 'tail') {
      at = next.length;
      band = 'tail';
    } else {
      at = normal.findIndex((v) => v.id === where);
      if (at === -1) return;
      band = normal[at].band;
    }
    next.splice(at, 0, { ...item, band });
    setPage(Math.floor(at / limit));
    if (last) next.push(last);
    change(next);
    select(item.id);
    query('');
    requestAnimationFrame(() =>
      list.current?.querySelector('[data-row="' + item.id + '"]')?.scrollIntoView({ block: 'nearest' }),
    );
  }
  // 使用指针捕获，避免 Windows WebView 的原生文件拖放接管列表排序。
  // 命中测试以行 ID 为准，释放在空白区或兜底行时取消，本次操作不修改草稿。
  function dropTarget(e) {
    const el = document.elementFromPoint(e.clientX, e.clientY)?.closest('[data-row]');
    return el && list.current?.contains(el) && !el.classList.contains('catch')
      ? Number(el.dataset.row)
      : null;
  }
  function grip(item) {
    if (item.band === 'last') return {};
    return {
      onPointerDown(e) {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
      },
      onPointerMove(e) {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const rect = list.current.getBoundingClientRect();
        if (e.clientY < rect.top + 24) list.current.scrollTop -= 12;
        if (e.clientY > rect.bottom - 24) list.current.scrollTop += 12;
        const target = dropTarget(e);
        setOver(target === item.id ? null : target);
      },
      onPointerUp(e) {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const target = dropTarget(e);
        setOver(null);
        if (target && target !== item.id) move(item, target);
      },
      onLostPointerCapture() {
        setOver(null);
      },
    };
  }
  function actions(e, r) {
    if (menu?.r.id === r.id) {
      setMenu(null);
      return;
    }
    const rect = e.currentTarget.getBoundingClientRect();
    trigger.current = e.currentTarget;
    setMenu({
      r,
      x: Math.max(8, rect.right - 164),
      y: rect.bottom + 216 > innerHeight ? Math.max(8, rect.top - 212) : rect.bottom + 4,
    });
  }
  const mi = menu && normal.indexOf(menu.r);
  const inMenu = (label, Symbol, fun, disabled = false, destructive = false) => (
    <button
      disabled={disabled}
      className={destructive ? 'danger' : ''}
      onClick={() => {
        setMenu(null);
        fun();
      }}
    >
      {icon(Symbol)}
      {label}
    </button>
  );
  const childEnv = { ...env, hasLast: !!last };
  function pick(r) {
    if (row && r !== row) {
      const fail = issue(section, row, env);
      if (fail) {
        setError(fail);
        form.current.scrollTop = 0;
        return;
      }
    }
    select(r.id);
    setFresh(null);
    // 单栏窗口选中列表项后把对应的表单带回可视区域。
    if (matchMedia('(max-width: 719px)').matches) form.current?.closest('.split')?.scrollTo({ top: 0 });
  }
  function position(where) {
    const fail = issue(section, row, env);
    if (fail) {
      setError(fail);
      form.current.scrollTop = 0;
      return;
    }
    move(row, where);
    setFresh(null);
  }
  return (
    <div className={'split ' + (rule ? 'ruleWork' : 'groupWork')}>
      <section className="inspector">
        <div className="bar">
          {/* 将动词和宾语作为整句翻译，避免 React 拆成两段后在英文里粘连。 */}
          <h2>{(!row || active === fresh ? '新建' : '编辑') + subject}</h2>
          {row && active === fresh ? (
            <button className="textAct" onClick={stopAdding}>
              {icon(X)}取消新建
            </button>
          ) : (
            <button className="textAct" onClick={() => add()}>
              {icon(Plus)}新建
            </button>
          )}
        </div>
        <div ref={form} className="fields">
          <ErrorText text={error} />
          {row ? (
            rule ? (
              <RuleFields key={active} row={row} update={update} env={childEnv} advanced={openCode} />
            ) : (
              <GroupFields key={active} row={row} update={update} env={childEnv} />
            )
          ) : (
            <button className="subtle" onClick={() => add()}>
              {'添加' + subject}
            </button>
          )}
        </div>
        {row && row.type !== 'MATCH' && (
          <div className="placement">
            <button title="放在订阅条目之前" onClick={() => position('head')}>
              {icon(ArrowUpToLine)}
              {fresh === active ? '添加前置' + subject : '移至前置'}
            </button>
            <button
              title={rule ? '放在订阅规则之后、兜底之前' : '放在订阅代理组之后'}
              onClick={() => position('tail')}
            >
              {icon(ArrowDownToLine)}
              {fresh === active ? '添加后置' + subject : '移至后置'}
            </button>
          </div>
        )}
      </section>
      <section className="inventory">
        <div className="bar">
          <h2>
            {rule ? '匹配顺序' : '代理组列表'}
            <span className="count" aria-live="polite">
              {q ? matches.length + ' / ' : ''}
              {rows.length}
            </span>
          </h2>
          <Finder value={q} onChange={query} label={rule ? '搜索规则或策略' : '搜索组名或成员'} />
          <button className="subtle" onClick={openCode}>
            {icon(CodeXml)}高级
          </button>
        </div>
        <div
          className="list"
          ref={list}
          onWheel={() => {
            if (menu) setMenu(null);
          }}
        >
          {filtered.map((r, index) => {
            const idx = indexOf.get(r.id),
              sel = r === row,
              isLast = r.band === 'last',
              showBand = filtered[index - 1]?.band !== r.band;
            const key = rule ? (r.type === 'MATCH' ? '其余流量' : r.value) : r.name;
            const target = rule
              ? r.target
              : ['include-all', 'include-all-proxies', 'include-all-providers'].some((k) => r[k])
                ? '自动引入'
                : (r.proxies?.length || 0) + (r.use?.length || 0) + ' 个成员';
            const type = rule ? r.type : kinds[r.type] + ' · ' + r.type;
            return (
              <React.Fragment key={r.id}>
                {showBand && !isLast && (
                  <div className="band">
                    <span>{bandNames[r.band]}</span>
                    <i />
                    {r.band === 'tail' && rule && last && <span>在 MATCH 之前</span>}
                  </div>
                )}
                <div
                  className={
                    'orderRow ' +
                    (sel ? 'selected ' : '') +
                    (over === r.id ? 'over ' : '') +
                    (isLast ? 'catch' : '')
                  }
                  data-row={r.id}
                >
                  <span
                    className="grab"
                    {...grip(r)}
                    title={isLast ? '兜底始终位于末尾' : '拖动排序，也可在更多操作中移动'}
                  >
                    {icon(isLast ? LockKeyhole : GripVertical)}
                  </span>
                  <button className="item" aria-pressed={sel} onClick={() => pick(r)}>
                    {rule ? (
                      <span className="number">{String(idx + 1).padStart(2, '0')}</span>
                    ) : (
                      <span className="kindIcon">{icon(glyph[r.type] || Layers3, { size: 18 })}</span>
                    )}
                    <span className="mainCell">
                      <b translate={key && r.type !== 'MATCH' ? 'no' : undefined} title={key}>{key || (rule ? '待填写内容' : '未命名代理组')}</b>
                      <small className={rule ? 'mono' : ''}>{isLast ? 'MATCH · 兜底' : type}</small>
                    </span>
                    {rule && <span className="connector">{icon(CornerDownRight)}</span>}
                    <span className="dest" title={target}>
                      {target || '高级规则'}
                    </span>
                  </button>
                  <Tool
                    label={'更多操作 · ' + (key || '新条目')}
                    action={(e) => actions(e, r)}
                    aria-expanded={menu?.r.id === r.id}
                  >
                    {icon(Ellipsis, { size: 18 })}
                  </Tool>
                </div>
              </React.Fragment>
            );
          })}
          {!filtered.length && (
            <div className="blank">
              {icon(Search, { size: 24 })}
              {q ? '没有找到匹配项' : '暂无' + subject}
              <button className="textAct" onClick={() => (q ? query('') : add())}>
                {q ? '清除搜索' : '新建' + subject}
              </button>
            </div>
          )}
        </div>
        {pages > 1 && (
          <div className="pages">
            <button
              className="subtle"
              disabled={current === 0}
              onClick={() => {
                setPage(current - 1);
                list.current.scrollTop = 0;
              }}
            >
              上一页
            </button>
            <small>
              {current + 1} / {pages}
            </small>
            <button
              className="subtle"
              disabled={current + 1 === pages}
              onClick={() => {
                setPage(current + 1);
                list.current.scrollTop = 0;
              }}
            >
              下一页
            </button>
          </div>
        )}
        {menu && (
          <div
            ref={pop}
            className="menu"
            style={{ top: menu.y, left: menu.x }}
            onBlur={(e) => {
              if (
                e.relatedTarget &&
                !e.currentTarget.contains(e.relatedTarget) &&
                e.relatedTarget !== trigger.current
              )
                setMenu(null);
            }}
          >
            {inMenu('上移', ArrowUp, () => move(menu.r, normal[mi - 1].id), mi <= 0)}
            {inMenu(
              '下移',
              ArrowDown,
              () => move(menu.r, normal[mi + 1].id),
              mi < 0 || mi >= normal.length - 1,
            )}
            {inMenu('复制为新' + subject, Copy, () => add(menu.r), mi < 0)}
            {inMenu('删除' + subject, Trash2, () => onRemove(menu.r), false, true)}
          </div>
        )}
      </section>
    </div>
  );
}

// 高级模式复用同一份草稿。原文没有变化时保留行 ID 和前后置位置，避免空切换造成差异。
function readAdvanced(key, text, old) {
  const previous = sectionText(key, old);
  if (text === previous) return old;
  let rows;
  if (key === 'rules') {
    rows = text
      .split('\n')
      .map((s) => s.trim())
      .filter((s) => s && !s.startsWith('#'))
      .map((s) => decodeRule(s));
    if (rows.some((r, i) => r.type === 'MATCH' && i !== rows.length - 1))
      throw Error('请把唯一的 MATCH 规则放在最后。');
    if (rows.some((r) => r.raw && !r.raw.includes(','))) throw Error('规则需包含类型、条件和策略。');
  } else {
    const value = load(text, { schema: CORE_SCHEMA });
    // 表单使用独立可编辑行，不能把别名当成多个独立对象再次展开。
    // 同时保护后续序列化，避免循环引用、精度丢失或合并字段造成静默改写。
    const visited = new WeakSet();
    function inspect(v) {
      if (typeof v === 'number' && (!Number.isFinite(v) || (Number.isInteger(v) && !Number.isSafeInteger(v))))
        throw Error('存在无法精确表示的数值，请保留原文。');
      if (v === null || typeof v !== 'object') return;
      if (visited.has(v) || Object.prototype.hasOwnProperty.call(v, '<<'))
        throw Error('表单不展开 YAML 引用或合并字段，请保留原文。');
      visited.add(v);
      Object.values(v).forEach(inspect);
    }
    inspect(value);
    const items = value?.['proxy-groups'] || value;
    if (!Array.isArray(items)) throw Error('请填写 YAML 列表。');
    rows = items.map((g) => {
      if (
        !g ||
        typeof g.name !== 'string' ||
        (g.type != null && typeof g.type !== 'string') ||
        !Object.keys(kinds).includes(g.type || 'select') ||
        [g.proxies, g.use].some(
          (v) => v != null && (!Array.isArray(v) || v.some((m) => typeof m !== 'string')),
        )
      )
        throw Error('请检查组名、类型和成员列表。');
      if (
        'id' in g ||
        'band' in g ||
        ['url', 'icon', 'strategy', 'expected-status', 'interval', 'timeout', 'tolerance'].some(
          (k) => g[k] != null && !['number', 'string'].includes(typeof g[k]),
        )
      )
        throw Error('订阅包含扩展字段，请用高级模式保留原文。');
      return groupItem({ ...g, type: g.type || 'select' });
    });
  }
  // 高级编辑插入新行时也保留能识别的前置和后置边界。
  if (rows.length === old.length)
    rows.forEach((r, i) => {
      if (r.type !== 'MATCH') r.band = old[i].band === 'last' ? 'tail' : old[i].band;
    });
  else if (old.length) {
    const byKey = (r) => (key === 'rules' ? ruleText(r) : r.name);
    const before = new Set(old.filter((r) => r.band === 'head').map(byKey));
    const after = new Set(old.filter((r) => r.band === 'tail').map(byKey));
    for (const r of rows) {
      if (!before.has(byKey(r))) break;
      r.band = 'head';
    }
    for (const r of [...rows].reverse()) {
      if (r.band === 'last') continue;
      if (!after.has(byKey(r))) break;
      r.band = 'tail';
    }
  }
  return rows;
}

// 独立保存每个区块，规则和代理组共用同一个编辑流程。
// 订阅原文、代理列表和 revision 必须来自同一次请求，避免异步切页后串用旧版本。
const apiKey = (key) => (key === 'groups' ? 'proxy-groups' : key);
function hydrate(key, text, edges) {
  const rows = readAdvanced(key, text, []);
  const [head, tail] = edges || [0, 0];
  const end = rows.length - (rows[rows.length - 1]?.band === 'last' ? 1 : 0);
  if (head + tail <= end)
    rows.forEach((r, i) => {
      if (i < head) r.band = 'head';
      else if (i >= end - tail && i < end) r.band = 'tail';
    });
  return rows;
}
function Editor({ sub, services, close }) {
  const previewOnly = !!services.previewOnly;
  const info = useMemo(
    () => ({ name: sub.name, url: '', host: sub.host, route: sub.downloadRoute || 'system' }),
    [sub],
  );
  const [section, setSection] = useState(previewOnly ? 'effective' : 'info'),
    [doc, setDoc] = useState(previewOnly ? null : { initial: info });
  const [draft, put] = useState(previewOnly ? null : info),
    [advanced, setAdvanced] = useState(null);
  const [error, fail] = useState(''),
    [ask, prompt] = useState(null),
    [removed, undo] = useState(null);
  const [result, notify] = useState(''),
    [resetting, reset] = useState(false);
  const [chosen, select] = useState(),
    [busy, lock] = useState(false);
  const [incremental, setIncremental] = useState(false);
  const ref = useRef(),
    read = useRef(),
    status = useRef(),
    writing = useRef(false);
  const visual = ['groups', 'rules'].includes(section),
    isRule = section === 'rules';
  const effective = section.startsWith('effective');
  const managed = effective || section === 'network' || section === 'history';
  const readOnly = effective || section === 'history';
  // 高级模式输入时不重新序列化数万条规则。切换表单或更改草稿后才生成一次基线。
  const baseline = useMemo(
    () =>
      !doc || !visual || advanced === null ? null : doc.rawOnly ? doc.text : sectionText(section, draft),
    [doc, draft, visual, advanced === null, section],
  );
  const dirty =
    !!doc &&
    (resetting ||
      (visual && incremental !== !!doc.editor?.incremental) ||
      !same(draft, doc.initial) ||
      (advanced !== null && advanced !== baseline));
  const env = useMemo(
    () => ({
      groups: section === 'groups' ? draft || [] : (doc?.editor?.groups || []).map((name) => ({ name })),
      nodes: doc?.editor?.nodes || [],
      providers: doc?.editor?.providers || [],
    }),
    [doc, draft, section],
  );
  function change(next) {
    fail('');
    notify('');
    reset(false);
    put(next);
  }
  useLayoutEffect(() => {
    const dialog = ref.current;
    dialog.showModal();
    dialog.querySelector('h1').focus({ preventScroll: true });
    if (previewOnly) void goto('effective');
    return () => {
      read.current?.abort();
      dialog.close();
    };
  }, []);
  async function goto(key) {
    read.current?.abort();
    setSection(key);
    setAdvanced(null);
    reset(false);
    undo(null);
    fail('');
    notify('');
    select(null);
    if (key === 'info') {
      put(info);
      setDoc({ initial: info });
      return;
    }
    setDoc(null);
    put(null);
    const controller = (read.current = new AbortController());
    try {
      const res = await services.post('document', { id: sub.id, section: apiKey(key) }, controller.signal);
      if (controller.signal.aborted) return;
      let initial = key === 'network' ? res.network : res.text;
      if (key === 'rules' || key === 'groups') {
        setIncremental(!!res.editor?.incremental);
        try {
          initial = hydrate(key, res.text, res.editor?.edges);
        } catch (e) {
          // 对表单不能表示的字段保留原文。禁止用空表单误覆盖原始配置。
          initial = [];
          res.rawOnly = true;
          setAdvanced(res.text);
          fail(e.message.split('\n')[0]);
        }
        select(initial[0]?.id);
      }
      put(initial);
      setDoc({ ...res, initial });
    } catch (e) {
      if (!controller.signal.aborted) fail(e.message);
    }
  }
  function leave(key) {
    if (writing.current || ask) return;
    const go = () => (key ? goto(key) : close());
    if (!dirty) {
      go();
      return;
    }
    prompt({
      title: '放弃本页修改？',
      hint: '未保存的修改会丢失。',
      action: '放弃修改',
      danger: true,
      run: go,
    });
  }
  function check(rows) {
    for (const [i, r] of rows.entries()) {
      const err = issue(section, r, { ...env, groups: isRule ? env.groups : rows });
      if (err) {
        select(r.id);
        throw Error('第 ' + (i + 1) + ' 项，' + err);
      }
    }
  }
  function back() {
    try {
      const next = readAdvanced(section, advanced, draft);
      if (next !== draft) {
        check(next);
        const at = draft.findIndex((item) => item.id === chosen);
        select(next[at]?.id ?? next[0]?.id);
        change(next);
        undo(null);
      }
      setAdvanced(null);
      fail('');
    } catch (e) {
      fail(e.message.split('\n')[0]);
    }
  }
  // 写请求开始后只允许等待后端完成。即使保存后的状态轮询失败，也不能重新提交一次写入。
  async function submit(endpoint, body) {
    if (writing.current) return;
    writing.current = true;
    lock(true);
    fail('');
    notify('');
    const exporting = body.section === 'export' || body.section === 'export-bundle';
    const finish = services.progress(
      status.current,
      exporting
        ? '正在导出文件'
        : body.url
          ? '正在下载并校验新订阅'
          : body.rollback
            ? '正在检查历史配置'
            : body.action === 'clear'
              ? '正在清空历史'
              : '正在保存订阅',
    );
    let response;
    try {
      response = await services.post(endpoint, body);
    } catch (e) {
      fail(e.message);
      return;
    } finally {
      finish();
      writing.current = false;
      lock(false);
    }
    // 预览弹窗独立于编辑器。取消时留下当前主文件草稿或历史列表以便继续修改。
    if (response.cancelled) return;
    if (response.cleared) {
      await goto('history');
      return;
    }
    if (exporting) {
      notify('文件已导出至 ' + response.path);
      return;
    }
    close();
    services.saved(response);
  }
  function save() {
    if (!doc || writing.current) return;
    // 只查看后按保存，不应生成覆盖、暂停远程刷新或重建端口。
    if (!dirty) {
      close();
      return;
    }
    const body = { id: sub.id };
    if (section === 'info') {
      const err = issue(section, draft, env);
      if (err) {
        fail(err);
        return;
      }
      body.name = draft.name.trim();
      if (!sub.local) body.downloadRoute = draft.route;
      if (!draft.url.trim()) return submit('rename', body);
      body.url = draft.url.trim();
      body.discardFile = !!sub.localFile;
      if (sub.localFile)
        return prompt({
          title: '覆盖本地文件？',
          hint: '更换链接将覆盖手动修改的文件。下载或解析失败时仍保留原文件。',
          action: '继续更换',
          run: () => submit('refresh', body),
        });
    } else {
      const edit = { section: apiKey(section), revision: doc.revision, text: null };
      if (section === 'file') edit.text = draft;
      else if (section === 'network') {
        const network = { ...draft };
        if (network.mtu != null) {
          network.mtu = Number(network.mtu);
          if (!Number.isInteger(network.mtu) || network.mtu < 1280 || network.mtu > 9000) {
            fail('MTU 需为 1280 到 9000 的整数');
            return;
          }
        }
        edit.network = network;
      } else if (!resetting) {
        if (incremental) edit.incremental = true;
        try {
          const rows = advanced === null ? draft : readAdvanced(section, advanced, draft);
          check(rows);
          edit.text = advanced ?? sectionText(section, rows);
          edit.edges = ['head', 'tail'].map((b) => rows.filter((r) => r.band === b).length);
        } catch (e) {
          // 原文存在扩展字段时，保留用户的高级编辑能力，并交给 Rust 解析和内核校验。
          if (doc.rawOnly && advanced !== null) edit.text = advanced;
          else {
            fail(e.message.split('\n')[0]);
            return;
          }
        }
      }
      body.edit = edit;
    }
    submit('refresh', body);
  }
  function remove(r) {
    if (!isRule && draft.some((g) => g.proxies?.includes(r.name))) {
      fail('“' + r.name + '”仍被其他代理组引用，请先更改成员。');
      return;
    }
    const next = draft.filter((i) => i.id !== r.id);
    undo({ r, index: draft.indexOf(r) });
    change(next);
    if (chosen === r.id) select(next[0]?.id);
  }
  function restore() {
    prompt({
      title: '恢复订阅原值？',
      hint: '用当前文件的内容替换本页草稿，保存后生效。',
      action: '恢复原值',
      run: () => {
        const original = Array.isArray(doc.editor.original) ? doc.editor.original : [];
        const text = isRule ? original.join('\n') : dump(original, { lineWidth: -1 });
        try {
          const rows = hydrate(section, text);
          change(rows);
          select(rows[0]?.id);
          setAdvanced(null);
        } catch {
          change([]);
          setAdvanced(text);
        }
        undo(null);
        reset(true);
      },
    });
  }
  function exportFile() {
    if (dirty) {
      fail('请先保存文件，再导出已保存的内容。');
      return;
    }
    prompt({
      title: '导出配置文件？',
      hint: doc.canBundle
        ? '仅导出主文件时，导入需另选本地集合。附件包可能含明文密码，不含单独保存的覆写和远程缓存。'
        : '文件可能含节点密码，不含单独编辑的规则和代理组。请妥善保管。',
      action: '确认导出',
      // 每次打开都默认仅导出当前主文件。附件可能含原文没有的凭据，必须显式选择。
      includeAssets: doc.canBundle ? false : undefined,
      run: (includeAssets) => submit('document', {
        id: sub.id, section: includeAssets ? 'export-bundle' : 'export', revision: doc.revision,
      }),
    });
  }
  function leading() {
    if (!doc) return null;
    if (readOnly)
      return (
        <div className="note">
          {icon(ShieldCheck)}
          {effective ? '仅查看，不会切换实际模式' : '历史仅保存在本机'}
        </div>
      );
    if (section === 'network')
      return (
        <button
          type="button"
          className="reset"
          disabled={Object.values(draft).every((v) => v == null)}
          onClick={() => change(Object.fromEntries(Object.keys(draft).map((k) => [k, null])))}
        >
          {icon(RefreshCcw)}全部跟随应用
        </button>
      );
    if (section === 'file')
      return (
        <Glass id="exportSub" icon={icon(Download)} iconPosition="start" onClick={exportFile}>
          导出文件
        </Glass>
      );
    if (removed && advanced === null)
      return (
        <div className="inline">
          <small>已删除{isRule ? '规则' : '代理组'}</small>
          <button
            className="textAct"
            onClick={() => {
              const next = [...draft];
              if (removed.r.band === 'last' && next.some((r) => r.band === 'last')) {
                fail('请只保留一条 MATCH 规则。');
                return;
              }
              // 删除后可能发生其他移动，先确定该分区的新边界，避免撤销后分区交错。
              const order = Object.keys(bandNames),
                rank = (r) => order.indexOf(r.band),
                band = rank(removed.r);
              const low = next.filter((r) => rank(r) < band).length,
                high = next.filter((r) => rank(r) <= band).length;
              next.splice(Math.max(low, Math.min(high, removed.index)), 0, removed.r);
              change(next);
              select(removed.r.id);
              undo(null);
            }}
          >
            {icon(Undo2)}撤销
          </button>
        </div>
      );
    if (visual && doc.custom && !resetting)
      return (
        <button className="reset" onClick={restore}>
          {icon(RefreshCcw)}恢复订阅原值
        </button>
      );
    if (!visual && sub.local) return null;
    return (
      <div className="note">
        {icon(visual ? FolderSync : ShieldCheck)}
        {visual
          ? resetting
            ? '保存后恢复订阅原值'
            : incremental
              ? '仅保留本地修改，其余跟随订阅。'
              : '保存本页会覆盖整段，刷新订阅仍保留。'
          : '原链接已隐藏'}
      </div>
    );
  }
  return (
    <dialog
      id="renameDialog"
      className="editor"
      ref={ref}
      aria-labelledby="renameHeading"
      onCancel={(e) => {
        e.preventDefault();
        if (!ask) leave();
      }}
    >
      <header inert={busy} className={previewOnly ? 'previewOnly' : ''}>
        <div className="editorBrand">
          <img src="/mark.svg" alt="" />
          <div>
            <h1 id="renameHeading" tabIndex={-1}>
              {previewOnly ? '生效配置' : '编辑订阅'}
            </h1>
            <span title={sub.name}>{sub.name}</span>
          </div>
        </div>
        {!previewOnly && (
          <GlassTabs
            aria-label="订阅编辑选项"
            size="md"
            className="switcher"
            options={tabs.map(([value, label, Icon]) => ({ value, label, icon: icon(Icon) }))}
            value={managed ? 'manage' : section}
            onValueChange={(v) => {
              if (v !== (managed ? 'manage' : section)) leave(v === 'manage' ? 'network' : v);
            }}
          />
        )}
        <div className="topTools">
          <Tool label={previewOnly ? '关闭预览' : '关闭编辑订阅'} action={() => leave()}>
            {icon(X, { size: 18 })}
          </Tool>
        </div>
      </header>
      <div className="bodyArea" key={section} inert={busy}>
        {managed && !previewOnly && <ManagementNav section={section} leave={leave} />}
        {visual && doc && !resetting && (
          <div className="patchMode">
            <Select
              label="覆写模式"
              items={[
                [true, '增量覆写'],
                [false, '整段覆写'],
              ]}
              value={String(incremental)}
              onChange={(v) => setIncremental(v === 'true')}
            />
            <small>
              {incremental
                ? '刷新时保留你的增删改与排序，自动接收订阅的其他变化。'
                : '固定当前列表，刷新时不接收此区块的新内容。'}
            </small>
          </div>
        )}
        {!doc ? (
          <div className="loading">
            {error ? (
              <button className="subtle" onClick={() => goto(section)}>
                {icon(RefreshCcw)}重新读取
              </button>
            ) : (
              '正在读取订阅…'
            )}
          </div>
        ) : section === 'network' ? (
          <NetworkOptions defaults={doc.defaults} draft={draft} change={change} />
        ) : effective ? (
          <EffectiveView doc={doc} navigate={goto} CodeEditor={CodeEditor} Select={Select} />
        ) : section === 'history' ? (
          <VersionList
            doc={doc}
            rollback={(record) =>
              submit('refresh', { id: sub.id, rollback: { record, revision: doc.revision } })
            }
            clear={() =>
              prompt({
                title: '清空本地历史？',
                hint: '此订阅的所有历史版本将被移除。当前配置保持不变。',
                action: '确认清空',
                danger: true,
                run: () => submit('review', { id: sub.id, action: 'clear', revision: doc.revision }),
              })
            }
          />
        ) : section === 'info' ? (
          <InfoPage data={draft} set={change} local={sub.local} save={save} />
        ) : section === 'file' || advanced !== null ? (
          <SourcePage
            name={sub.name}
            local={sub.local}
            recovered={doc.recovered}
            file={advanced ?? draft}
            change={(v) => {
              fail('');
              notify('');
              if (advanced !== null) {
                reset(false);
                setAdvanced(v);
              } else change(v);
            }}
            advanced={advanced !== null}
            isRule={isRule}
            back={back}
          />
        ) : (
          <Workspace
            section={section}
            env={env}
            rows={draft}
            change={change}
            selected={chosen}
            select={select}
            onRemove={remove}
            openCode={() => {
              fail('');
              setAdvanced(sectionText(section, draft));
            }}
          />
        )}
      </div>
      <div ref={status} id="editStatus" role="status" />
      <div id="renameError">
        {(error || result) && (
          <div className="banner">
            {error ? <ErrorText text={error} /> : <span role="status">{result}</span>}
            {doc && (
              <Tool
                label="关闭提示"
                action={() => {
                  fail('');
                  notify('');
                }}
              >
                {icon(X)}
              </Tool>
            )}
          </div>
        )}
      </div>
      <footer inert={busy}>
        <div className="lead">{leading()}</div>
        <div className="end">
          {dirty && <span className="edited">本页未保存</span>}
          <Glass id="renameCancel" onClick={() => leave()}>
            {readOnly ? '关闭' : '取消'}
          </Glass>
          {!readOnly && (
            <Glass id="renameSave" primary disabled={!doc || busy} onClick={save}>
              保存
            </Glass>
          )}
        </div>
      </footer>
      {ask && (
        <Layer title={ask.title} close={() => prompt(null)}>
          <p>{ask.hint}</p>
          {ask.includeAssets !== undefined && (
            <label className="check">
              <input
                type="checkbox"
                checked={ask.includeAssets}
                onChange={(event) => prompt({ ...ask, includeAssets: event.target.checked })}
              />
              包含本地集合附件（.pssub）
            </label>
          )}
          <div className="miniActions">
            <Glass onClick={() => prompt(null)}>取消</Glass>
            <Glass
              primary={!ask.danger}
              extra={ask.danger ? 'danger' : ''}
              onClick={() => {
                prompt(null);
                ask.run(ask.includeAssets);
              }}
            >
              {ask.action}
            </Glass>
          </div>
        </Layer>
      )}
    </dialog>
  );
}

// 每次打开都创建全新草稿。卸载对话框后不在 DOM、全局状态或浏览器存储里保留密钥。
const container = document.getElementById('profileEditor');
const editorHost = document.createElement('div');
container.append(editorHost);
const root = createRoot(editorHost);
// 刷新、替换链接、更新集合、修改主文件、回滚共用一个模态层。采用独立的
// React 根，弹层关闭后立即卸载详情；未提交的编辑器草稿不因预览而被清空。
window.reviewProfile = (diff) =>
  new Promise((resolve) => {
    const host = document.createElement('div');
    container.append(host);
    const modal = createRoot(host);
    let done = false;
    function finish(apply) {
      if (done) return;
      done = true;
      modal.unmount();
      host.remove();
      resolve(apply);
    }
    modal.render(
      <Layer
        extra="reviewLayer"
        title={diff.reason === 'rollback' ? '回滚前检查' : '订阅变更预览'}
        close={() => finish(false)}
      >
        <ReviewContent diff={diff} />
        <div className="miniActions">
          <Glass onClick={() => finish(false)}>取消</Glass>
          <Glass primary onClick={() => finish(true)}>
            {diff.reason === 'rollback' ? '确认回滚' : '应用更新'}
          </Glass>
        </div>
      </Layer>,
    );
  });
window.openProfileEditor = (sub, services) => {
  const opener = document.activeElement;
  const close = () => {
    root.render(null);
    // 轮询可能重建同一张订阅卡片，按订阅 ID 重新定位原按钮，避免焦点落回页面开头。
    requestAnimationFrame(() => {
      const button = opener?.isConnected
        ? opener
        : Array.from(document.querySelectorAll('[data-sub-action=edit]')).find(
            (el) => el.dataset.subId === sub.id,
          );
      button?.focus({ preventScroll: true });
    });
  };
  root.render(<Editor key={uid()} sub={sub} services={services} close={close} />);
};
