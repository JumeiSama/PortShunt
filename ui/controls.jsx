import { createRoot } from 'react-dom/client';
import { GlassTabs } from '@/components/liquid-glass/glass-tabs';
import { GlassButton } from '@/components/liquid-glass/glass-button';

// 只在 React 首次提交成功后隐藏原控件。静态链接仍能被索引、复制和直接访问。
// 原页面负责业务动作与校验，组件只同步其公开状态，不增加第二条网络请求路径。
export function enhance(source, className, draw) {
  const host = document.createElement('div');
  host.className = 'optics ' + className;
  source.after(host);
  const root = createRoot(host);
  function update() {
    host.title = source.title;
    root.render(draw(host));
  }
  const mounted = new MutationObserver(() => {
    source.classList.add('enhanced-source');
    mounted.disconnect();
  });
  mounted.observe(host, {childList: true});
  // 限定观察范围，避免统计采样或页面动画导致整页 React 重绘。
  new MutationObserver(update).observe(source, {
    attributes: true, subtree: true, childList: true, characterData: true,
    attributeFilter: ['aria-pressed','aria-checked','disabled','title','hidden']
  });
  update();
  return update;
}

export function choices(group, size) {
  const buttons = Array.from(group.children);
  enhance(group, 'choice', host => {
    host.inert = buttons.every(b => b.disabled);
    return <GlassTabs size={size} aria-label={group.getAttribute('aria-label')}
      options={buttons.map((b,i) => ({value: String(i), label: b.textContent}))}
      value={String(buttons.findIndex(b => b.getAttribute('aria-pressed') === 'true'))}
      onValueChange={value => buttons[Number(value)].click()} />;
  });
}

export function action(source, size = 'sm') {
  enhance(source, 'press', host => {
    host.hidden = source.hidden;
    // 真正的表单提交由原按钮触发。显式使用普通按钮，避免组件位于 form 内时重复提交。
    const link = source instanceof HTMLAnchorElement;
    return <GlassButton size={link ? 'lg' : size} type="button" asChild={link} material="tinted"
      className="glass-primary text-white" tempo="quick" disabled={source.disabled}
      onClick={link ? undefined : () => { if (!source.disabled) source.click(); }}>
      {link ? <a href={source.getAttribute('href')}>{source.textContent.trim()}</a> : source.textContent}
    </GlassButton>;
  });
}
