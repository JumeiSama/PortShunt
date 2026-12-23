import './subscription-editor';
import { Switch } from '@/components/liquid-glass/controls/Switch';
import { GlassTabs } from '@/components/liquid-glass/glass-tabs';
import { enhance, choices, action } from './controls';

const byId = id => document.getElementById(id);
const settings = [];
function toggle(source, label, kind) {
  const field = source.querySelector('input');
  const note = source.querySelector('small');
  // 增强控件可能晚于首轮翻译完成挂载。每次同步都从原始控件读取当前显示文案，
  // 避免首次加载英文后切回中文，沿用初始化时捕获的英文标题。
  const heading = field && source.querySelector('b');
  const rail = kind === 'rail' || kind === 'lan-switch' || kind === 'switch-tile';
  const read = () => field ? field.checked : source.getAttribute('aria-checked') === 'true';
  // :disabled 也覆盖上层 fieldset 的禁用状态，避免 PAC / TUN 锁定时增强开关仍可点。
  const disabled = () => (field || source).matches(':disabled');
  let requested, revision = 0;
  const sync = enhance(source, kind === 'rail' ? 'flip' : 'flip ' + kind, () => {
    const checked = read();
    // 滑块在松手时先响应。若后端拒绝请求或用户取消授权，按实际值恢复开关位置。
    // 托盘操作也从同一个状态源回读，防止出现两个互相矛盾的开关。
    if (requested !== undefined && !disabled()) {
      if (checked !== requested) revision++;
      requested = undefined;
    }
    // 侧栏名称是独立的页面入口，不能再用关联 label 代理点击。只为轨道提供读屏名称。
    return <Switch key={revision} label={rail ? '' : (heading?.textContent || window.psT?.(label) || label)} ariaLabel={source.getAttribute('aria-label') || undefined}
      labelSide="left" description={note?.textContent}
      size={field ? 'md' : 'sm'} color="#087f65"
      theme={['black', 'pure-black'].includes(document.documentElement.dataset.theme) ? 'dark' : 'light'}
      checked={checked} disabled={disabled()} onChange={next => {
        if (read() === next || disabled()) return;
        requested = next;
        (field || source).click();
        // 无订阅等提前返回的操作也要回滚，不能依赖下一次轮询。
        sync();
      }} />;
  });
  if (field) settings.push(sync);
  return sync;
}

// CSS 滑块无需 WebGL。若脚本未能挂载，增强逻辑会保留可操作的原生控件。
function mountSwitches() {
  const switches = [
    toggle(byId('proxyButton'), '系统代理', 'rail'),
    toggle(byId('serviceButton'), '多端口代理', 'rail'),
    toggle(byId('dashTun'), '虚拟网卡 TUN', 'switch-tile'),
    toggle(byId('dashLan'), '局域网代理', 'lan-switch'),
    ...Array.from(document.querySelectorAll('.setting-toggle'), label =>
      toggle(label, label.querySelector('b').textContent, 'preference'))
  ];
  // checked 是 DOM 属性而非 HTML 特性，偏好从后端写回时由渲染函数显式通知。
  document.addEventListener('portshunt:settings', () => settings.forEach(sync => sync()));
  document.addEventListener('portshunt:language', () => switches.forEach(sync => sync()));
  new MutationObserver(() => switches.forEach(sync => sync())).observe(document.documentElement,
    {attributes:true, attributeFilter:['data-theme']});
}

mountSwitches();
for (const id of ['dashModes','modes']) choices(byId(id), 'sm');
for (const id of ['nodeTabs', 'ruleScopes', 'subscriptionTabs', 'connectionScopes', 'periods', 'rankBy']) choices(byId(id), 'md');
for (const id of ['dashDelay', 'groupTest', 'enableSelected', 'disableSelected', 'refreshLogs']) action(byId(id));
for (const id of ['saveSettings', 'addSubscription']) action(byId(id), 'md');

// 网卡选项由首次有效采样动态加入。按 option.value 对齐选择，追加选项不会改动当前口径。
// 由原生 change 统一清空历史曲线和重新采样，键盘、鼠标都只触发一次。
const scope = byId('trafficScope');
const syncScope = enhance(scope, 'choice scope-picker', () =>
  <GlassTabs size="md" aria-label={scope.getAttribute('aria-label')} value={scope.value}
    options={Array.from(scope.options, item => ({value: item.value, label: item.text}))}
    onValueChange={value => {
      if (value === scope.value) return;
      scope.value = value;
      scope.dispatchEvent(new Event('change', {bubbles: true}));
    }} />);
scope.addEventListener('change', syncScope);
