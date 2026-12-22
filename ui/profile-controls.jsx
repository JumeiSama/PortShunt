import React, { useState } from 'react';
import { Clock3, Eye, Network, RotateCcw, ShieldCheck, SlidersHorizontal } from 'lucide-react';

// 编辑器内所有比较和提交都使用固定英文键。展示时才取翻译，避免用户
// 切换界面语言后错误解析复选项、历史来源或代理模式。
const t = (label) => window.psT?.(label) ?? label;
const icon = (Icon) => <Icon size={16} strokeWidth={1.65} aria-hidden="true" />;
const pages = [
  ['network', '网络覆写', Network],
  ['effective', '生效配置', Eye],
  ['history', '版本历史', Clock3],
];

export function ManagementNav({ section, leave }) {
  return (
    <nav className="configNav" aria-label={t('配置管理')}>
      {pages.map(([key, title, Icon]) => (
        <button
          key={key}
          type="button"
          aria-pressed={section.startsWith(key)}
          onClick={() => !section.startsWith(key) && leave(key)}
        >
          {icon(Icon)}
          {t(title)}
        </button>
      ))}
    </nav>
  );
}

const dns = [
  ['dns', 'DNS 服务器', 'lines', '每行一个 IP 或 DNS 服务网址，留空使用系统解析'],
  ['dnsPolicy', 'DNS 分流', 'lines', '每行填写 域名=服务器'],
  ['fakeIp', 'Fake-IP', 'boolean'],
  ['fakeFilter', 'Fake-IP 排除域名', 'lines', '每行一个域名，启用 Fake-IP 后生效'],
];
const tun = [
  ['stack', '协议栈', 'stack'],
  ['mtu', 'MTU', 'number', '1280 – 9000'],
  ['strictRoute', '严格路由', 'boolean'],
  ['dnsHijack', 'DNS 劫持', 'boolean'],
  ['interface', '出口网卡', 'text', '留空自动检测'],
  ['excludeAddress', '排除网段', 'lines', '每行一个 CIDR，最多 128 条'],
];
function NetworkField({ item: [key, label, kind, hint], defaults, value, update }) {
  const inherited = value === null || value === undefined;
  const current = inherited ? defaults[key] : value;
  const title = t(label);
  const props = {
    id: 'netPatch-' + key,
    disabled: inherited,
    'aria-label': title,
    value: current ?? '',
    onChange: (e) => update(e.target.value),
  };
  // null 唯一表示跟随，空字符串和 false 是有效的覆写。例如关闭全局已经
  // 打开的 Fake-IP 或清空全局排除列表时，不能把这两个值当作“未设置”。
  return (
    <div className={'netField ' + (kind === 'lines' || key === 'interface' ? 'wide' : '')}>
      <div className="inline">
        <label className="label" htmlFor={props.id}>
          {title}
        </label>
        <label className="inherit">
          <input
            type="checkbox"
            aria-label={title + ' · ' + t('跟随应用')}
            checked={inherited}
            onChange={(e) => update(e.target.checked ? null : defaults[key])}
          />
          {t('跟随应用')}
        </label>
      </div>
      {kind === 'lines' ? (
        <textarea {...props} rows={2} wrap="soft" spellCheck={false} placeholder={t(hint)} />
      ) : kind === 'stack' ? (
        <select {...props}>
          {['mixed', 'system', 'gvisor'].map((s) => (
            <option key={s}>{s}</option>
          ))}
        </select>
      ) : kind === 'boolean' ? (
        <select {...props} value={String(!!current)} onChange={(e) => update(e.target.value === 'true')}>
          <option value="true">{t('已开启')}</option>
          <option value="false">{t('已关闭')}</option>
        </select>
      ) : (
        <input
          {...props}
          type={kind}
          min={kind === 'number' ? 1280 : undefined}
          max={kind === 'number' ? 9000 : undefined}
          spellCheck={false}
          placeholder={t(hint)}
        />
      )}
    </div>
  );
}
export function NetworkOptions({ defaults, draft, change }) {
  return (
    <div className="configScroll">
      <p className="configHint">{t('取消勾选后，可为本订阅单独设置。仅对系统代理和 TUN 生效。')}</p>
      <div className="netGrid">
        {[
          [dns, 'DNS'],
          [tun, 'TUN'],
        ].map(([fields, title]) => (
          <section className="netPanel" key={title}>
            <h2>
              {icon(title === 'DNS' ? Network : SlidersHorizontal)}
              {title}
            </h2>
            {fields.map((field) => (
              <NetworkField
                key={field[0]}
                item={field}
                defaults={defaults}
                value={draft[field[0]]}
                update={(v) => change({ ...draft, [field[0]]: v })}
              />
            ))}
          </section>
        ))}
      </div>
    </div>
  );
}

export function EffectiveView({ doc, navigate, CodeEditor, Select }) {
  const [pane, setPane] = useState('yaml');
  const entries = Object.entries(doc.labels || {});
  const modes = [
    ['rule', '规则模式'],
    ['global', '全局模式'],
    ['direct', '直连模式'],
  ];
  return (
    <div className="effectiveView">
      <div className="configToolbar">
        <Select
          label={t('预览模式')}
          value={doc.mode}
          items={modes.map(([key, label]) => [key, t(label)])}
          onChange={(mode) => navigate('effective-' + mode)}
        />
        <div className="configChoices">
          {[
            ['yaml', 'YAML'],
            ['tun', 'TUN'],
            ['labels', '名称对照'],
          ].map(([v, label]) => (
            <button type="button" key={v} aria-pressed={v === pane} onClick={() => setPane(v)}>
              {t(label)}
            </button>
          ))}
        </div>
      </div>
      <p className="configHint">
        {icon(ShieldCheck)}
        {t('只读预览已保存的配置。凭据和节点地址已隐藏，临时端口以 0 表示。')}
        {doc.skipped > 0 && (
          <span className="danger">
            {t('已跳过')} {doc.skipped} {t('项')}
          </span>
        )}
      </p>
      {pane === 'yaml' && <CodeEditor readOnly value={doc.text} label={t('生效配置 YAML')} />}
      {pane === 'tun' && (
        <div className="configSheet">
          <small>{t('网卡助手单独接收这些选项，只有开启 TUN 时才应用。')}</small>
          <dl>
            {tun.map(([key, title]) => {
              const v = doc.tun[key];
              return (
                <React.Fragment key={key}>
                  <dt>{t(title)}</dt>
                  <dd>
                    {typeof v === 'boolean'
                      ? t(v ? '已开启' : '已关闭')
                      : v || t(key === 'interface' ? '自动检测' : '无')}
                  </dd>
                </React.Fragment>
              );
            })}
          </dl>
        </div>
      )}
      {pane === 'labels' && (
        <div className="configSheet">
          <small>{t('在 YAML 中查找内部标识，可定位对应的节点与代理组。')}</small>
          <dl>
            {entries.map(([id, name]) => (
              <React.Fragment key={id}>
                <dt translate="no">{name}</dt>
                <dd translate="no">{id}</dd>
              </React.Fragment>
            ))}
          </dl>
        </div>
      )}
    </div>
  );
}

const reasons = {
  scheduled: '自动更新前',
  refresh: '手动刷新前',
  resources: '更新集合前',
  file: '修改主文件前',
  rules: '修改规则前',
  groups: '修改代理组前',
  network: '修改网络覆写前',
  rollback: '上次回滚前',
  overrides: '修改优先规则前',
};
export function VersionList({ doc, rollback, clear }) {
  return (
    <section className="configScroll historyPage">
      <div className="configToolbar">
        <h2>{t('本机历史')}</h2>
        <button
          type="button"
          className="textAct"
          disabled={!doc.versions.length && !doc.incomplete}
          onClick={clear}
        >
          {t('清空历史')}
        </button>
      </div>
      <p className="configHint">
        {t('仅记录内容有变化的版本。每条订阅最多 8 份，共 64 MiB。回滚会保留当前订阅地址和端口备注。')}
      </p>
      {doc.hold && <p className="configWarning">{t('已暂停自动更新，手动刷新后恢复。')}</p>}
      {doc.incomplete && (
        <p className="configWarning">
          {t('本机历史文件缺失或损坏。清空历史可重新开始记录，当前订阅不受影响。')}
        </p>
      )}
      {!doc.versions.length && (
        <div className="configEmpty">
          {icon(Clock3)}
          {t('还没有可恢复的版本')}
        </div>
      )}
      {doc.versions.map((v) => (
        <article key={v.id} className="versionRow">
          <div>
            <strong>{t(reasons[v.reason] || '修改前')}</strong>
            <time dateTime={new Date(v.time * 1000).toISOString()}>
              {new Date(v.time * 1000).toLocaleString()}
            </time>
            <small>
              {v.nodes} {t('节点')} · {v.groups} {t('代理组')} · {v.rules} {t('规则')}
            </small>
          </div>
          <button type="button" className="subtle" onClick={() => rollback(v.id)}>
            {icon(RotateCcw)}
            {t('回滚')}
          </button>
        </article>
      ))}
    </section>
  );
}

// 来源名称均按 React 文本渲染。即使订阅把 HTML 填进节点名，浏览器也只
// 显示字符串。名称列表有上限，所有受到影响的本地端口仍完整列出。
export function ReviewContent({ diff }) {
  const portStatus = {
    blocked: '待重绑',
    interrupted: '当前线路失效',
    standby: '备用线路变化',
    route: '当前线路变化',
    updated: '保留绑定',
  };
  const categories = [
    ['added', '新增'],
    ['removed', '移除'],
    ['changed', '变化'],
  ];
  const lists = [
    ['rules', '规则'],
    ['groups', '代理组'],
    ['assets', '集合'],
  ];
  return (
    <section className="reviewDetails">
      <div className="changeTotals">
        {categories.map(([key, label]) => (
          <div key={key}>
            <small>{t(label)}</small>
            <b>{diff[key].count}</b>
          </div>
        ))}
      </div>
      {!!diff.protected && (
        <p className="configWarning">
          {t('部分端口的原节点已失效。应用后会暂停转发，需在多端口代理中手动重绑。')}
        </p>
      )}
      {!!diff.interrupted && (
        <p className="configWarning">
          {t('中转或当前候选已失效。受影响的端口将拒绝转发，请检查代理链和候选出口。')}
        </p>
      )}
      {!!diff.needsSelection?.count && (
        <p className="configWarning">{t('原手选出口已失效。重新选择前，这些代理组会拒绝请求。')}</p>
      )}
      {!!diff.ports.length && (
        <section className="affectedPorts">
          <h3>
            {t('受影响的端口')} · {diff.ports.length}
          </h3>
          {diff.ports.map((row) => (
            <div key={row.port}>
              <b>{row.port}</b>
              <span translate="no">{row.name}</span>
              <span className={['blocked', 'interrupted'].includes(row.status) ? 'danger' : ''}>
                {t(portStatus[row.status] || '保留绑定')}
              </span>
            </div>
          ))}
        </section>
      )}
      {!diff.ports.length && (
        <div className="configHint">
          {icon(ShieldCheck)}
          {t('现有端口绑定不受影响')}
        </div>
      )}
      <div className="changeLists">
        {lists.map(([key, title]) => (
          <small key={key} className={diff[key].changed ? 'highlight' : ''}>
            {t(title)} {diff[key].before} → {diff[key].after}
            {diff[key].changed && diff[key].before === diff[key].after && ' · ' + t('内容变化')}
          </small>
        ))}
        {diff.networkChanged && <small className="highlight">{t('网络覆写有变化')}</small>}
      </div>
      {[
        ...categories,
        ['chains', '受影响的代理链'],
        ['customGroups', '受影响的自定义组'],
        ['needsSelection', '需重新选择出口的组'],
      ].map(([key, label]) => {
        const { names, count } = diff[key] || {};
        return (
          count > 0 && (
            <details key={key}>
              <summary>
                {t(label)} · {count}
              </summary>
              <div className="changeNames">
                {names.map((name, i) => (
                  <span key={i} translate="no">{name}</span>
                ))}
              </div>
              {count > names.length && <small>{t('仅展示前 200 个名称')}</small>}
            </details>
          )
        );
      })}
      {diff.stale > 0 && (
        <small className="danger">
          {t('使用缓存的集合')} · {diff.stale}
        </small>
      )}
      {!!diff.missingGeo?.length && (
        <small className="danger">
          {t('规则模式还需下载')} {diff.missingGeo.join(' / ')}
        </small>
      )}
      {diff.reason === 'rollback' && diff.rollbackHold && (
        <p className="configWarning">{t('回滚后暂停自动更新，手动刷新后恢复。')}</p>
      )}
      <small>{t('预览保留 5 分钟。取消不会更改当前订阅。')}</small>
    </section>
  );
}
