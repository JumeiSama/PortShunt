import { useState, useEffect } from 'react';
import { createRoot } from 'react-dom/client';
import { Switch } from '@/components/liquid-glass/controls/Switch';
import { getGlassRuntime } from '@/components/liquid-glass/controls/glass/runtime';
import { action, choices } from './controls';

const scheme = matchMedia('(prefers-color-scheme:dark)');
const theme = () => document.documentElement.classList.toggle('dark', scheme.matches);
scheme.addEventListener('change', theme);
theme();
action(document.querySelector('.cta'));
choices(document.getElementById('routes'), 'lg');

// 演示只改变页面中一条线路的标注。步骤按钮与滑块双向同步，不操作访客的网络。
const steps = document.querySelectorAll('.stepper button');
function DemoSwitch() {
  const active = () => steps[2].getAttribute('aria-pressed') === 'true';
  const [on, setOn] = useState(active);
  useEffect(() => {
    const observer = new MutationObserver(() => setOn(active()));
    observer.observe(steps[2], {attributes:true, attributeFilter:['aria-pressed']});
    return () => observer.disconnect();
  }, []);
  return <Switch checked={on} color="#087f65" label="模拟 TUN" labelSide="left"
    onChange={next => steps[next ? 2 : 1].click()} />;
}
// 渲染器异常时，页面原有的三个演示步骤仍可独立操作。
try {
  getGlassRuntime();
  createRoot(document.getElementById('demoTun')).render(<DemoSwitch />);
} catch (error) { console.warn('无法初始化演示滑块',error); }
