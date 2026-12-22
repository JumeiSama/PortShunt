import './subscription-editor';
import { createPortal } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { GlassLens } from '@/components/liquid-glass/glass-lens';
import { Switch } from '@/components/liquid-glass/controls/Switch';
import { getGlassRuntime } from '@/components/liquid-glass/controls/glass/runtime';
import { GlassTabs } from '@/components/liquid-glass/glass-tabs';
import { enhance, choices, action } from './controls';

const byId = id => document.getElementById(id);
// 主导航包含分组标题、动态计数和原生页面入口。用同一套 GlassTabs 内部的
// GlassLens 直接挂到现有列表，React 只负责画布，避免复制或重建原有按钮。
// 窄窗口的横向布局由列表的 aria-orientation 通知镜片。
const navigation = document.querySelector('.nav-list');
const lensRoot = createRoot(document.createDocumentFragment());
function syncLens() {
  const value = navigation.querySelector('[aria-selected=true]').dataset.view;
  lensRoot.render(createPortal(<GlassLens value={value} />, navigation));
}
navigation.addEventListener('portshunt:view', syncLens);
syncLens();

const settings = [];
function toggle(source, label, kind) {
  const field = source.querySelector('input');
  const note = source.querySelector('small');
  // WebGL 可能晚于首轮翻译完成挂载。每次同步都从原始控件读取当前显示文案，
  // 避免首次加载英文后切回中文，沿用初始化时捕获的英文标题。
  const heading = field && source.querySelector('b');
  const rail = kind === 'rail';
  const read = () => field ? field.checked : source.getAttribute(source.id === 'switchTun' ? 'aria-pressed' : 'aria-checked') === 'true';
  // :disabled 也覆盖上层 fieldset 的禁用状态，避免 PAC / TUN 锁定时增强开关仍可点。
  const disabled = () => (field || source).matches(':disabled');
  let requested, revision = 0;
  const sync = enhance(source, rail ? 'flip' : 'flip ' + kind, () => {
    const checked = read();
    // 滑块在松手时先响应。若后端拒绝请求或用户取消授权，按实际值重置其内部弹簧。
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

// Switch 只把轨道绘在共享画布上。先初始化上游渲染器，初始化异常时保留现有原生控件，
// 避免禁用硬件加速的 WebView 出现看不见的网络开关。
function mountSwitches() {
  const switches = [
    toggle(byId('proxyButton'), '系统代理', 'rail'),
    toggle(byId('serviceButton'), '多端口代理', 'rail'),
    toggle(byId('switchTun'), 'TUN', 'system-tun'),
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

// 初始化返回 Promise。同步 try/catch 无法捕获 WebGL2 不可用导致的异步拒绝。
// 成功前不挂载画布开关，保留原生的键盘、点击和无障碍状态。
getGlassRuntime().then(mountSwitches).catch(error => console.warn('无法初始化滑动开关',error));
for (const id of ['dashModes','modes']) choices(byId(id), 'sm');
for (const id of ['nodeTabs', 'subscriptionTabs', 'connectionScopes', 'periods', 'rankBy']) choices(byId(id), 'md');
for (const id of ['dashDelay', 'addPort', 'groupTest', 'enableSelected', 'testButton', 'refreshLogs']) action(byId(id));
for (const id of ['saveSettings', 'addSubscription']) action(byId(id), 'md');

// 网卡选项由首次有效采样动态加入。按 option.value 对齐选择，追加选项不会改动当前口径。
// 由原生 change 统一清空历史曲线和重新采样，键盘、鼠标都只触发一次。
const scope = byId('trafficScope');
const syncScope = enhance(scope, 'choice scope-picker', () =>
  <GlassTabs size="md" aria-label="流量范围" value={scope.value}
    options={Array.from(scope.options, item => ({value: item.value, label: item.text}))}
    onValueChange={value => {
      if (value === scope.value) return;
      scope.value = value;
      scope.dispatchEvent(new Event('change', {bubbles: true}));
    }} />);
scope.addEventListener('change', syncScope);
