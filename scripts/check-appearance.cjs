'use strict';

// 在浏览器中采样渲染后的文字与背景，直接覆盖媒体查询和变量替换后的颜色。
// 渐变需另外取最浅/最深的文字覆盖点，位图、阴影与抗锯齿不属于此项检查。
module.exports = function checkAppearance() {
  const rgba = color => color.match(/[\d.]+/g).map(Number);
  const over = (fg, bg, alpha = fg[3] ?? 1) => bg.map((c,i) => c + (fg[i] - c) * alpha);
  function luminance(rgb) {
    const [r,g,b] = rgb.map(v => v / 255).map(v => v <= .03928 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4);
    return r * .2126 + g * .7152 + b * .0722;
  }
  const hex = rgb => '#' + rgb.map(v => Math.round(v).toString(16).padStart(2, '0')).join('');
  const pairs = {};
  for (const el of document.body.querySelectorAll('*')) {
    if (!el.checkVisibility({opacityProperty:true,visibilityProperty:true}) || !el.getClientRects().length) continue;
    const style = getComputedStyle(el);
    if (el.matches('input[type=checkbox],input[type=radio],input[type=range]')) continue;
    if (!['INPUT','SELECT','TEXTAREA'].includes(el.tagName) &&
        ![...el.childNodes].some(n => n.nodeType === 3 && n.nodeValue.trim())) continue;
    // 语法高亮开启时 textarea 只接收输入，文字实际由相邻的 pre 逐行绘制。
    // 内容一致且绘制层可见才使用其文字色。纯文本模式和每个着色 span 仍单独检查。
    let textColor = style.color;
    if (el.matches('#subText:not(.plain)') && rgba(textColor)[3] === 0) {
      const pre = el.previousElementSibling;
      if (pre?.matches('pre') && pre.checkVisibility({opacityProperty:true,visibilityProperty:true}) &&
          Array.from(pre.children, line=>line.textContent).join('\n') === el.value.split('\n').map(line=>line || ' ').join('\n')) {
        textColor = getComputedStyle(pre).color;
      }
    }
    const layers = [];
    for (let node = el; node; node = node.parentElement) {
      const css = getComputedStyle(node);
      // 玻璃引擎接管背景后，DOM 背景变成透明。用与引擎同源的底色测文字对比度。
      if (node.matches('.glass-primary, #profileEditor .gl.primary')) {
        const fill = css.getPropertyValue(node.matches('.gl') ? '--accent' : '--button-fill').trim();
        if (/^#[0-9a-f]{6}$/i.test(fill)) {
          layers.push(fill.slice(1).match(/../g).map(pair => parseInt(pair,16)));
          break;
        }
      }
      if (node.matches('.hero')) {
        // 保守地取天空渐变最深（深色模式下最浅）的背景。
        layers.push(matchMedia('(prefers-color-scheme:dark)').matches ? [20,41,82] : [222,236,255]);
        break;
      }
      if (node.matches('.outlet') && css.backgroundImage !== 'none') {
        // 文字截止在出口卡片宽度 54% 内，取该区域最亮的渐变色。
        layers.push([19,87,206]);
        break;
      }
      layers.push(rgba(css.backgroundColor));
      if (layers.at(-1).length === 3) break;
    }
    const bg = layers.reverse().reduce((base,layer) => over(layer,base),[255,255,255]);
    const fg = over(rgba(textColor), bg);
    const a = luminance(fg), b = luminance(bg);
    const ratio = (Math.max(a,b) + .05) / (Math.min(a,b) + .05);
    const key = hex(fg) + '/' + hex(bg);
    pairs[key] = { ratio: +ratio.toFixed(3), element:el.id || el.className || el.tagName };
  }
  const savedY = scrollY;
  const small = innerWidth <= 500 ? [...document.querySelectorAll('a,button,summary')].filter(el => {
    const rect = el.getBoundingClientRect();
    if (!rect.width || !rect.height) return false;
    // 部分按钮通过绝对定位的透明伪元素扩大命中区。实际在两侧命中测试，
    // 既计入有效触控区域，也检测父容器裁切、其他按钮覆盖和 pointer-events。
    if (rect.width >= 44 && rect.height >= 44) return false;
    if (rect.width < 44 || !el.matches('.optics button')) return true;
    el.scrollIntoView({block:'center', behavior:'instant'});
    const box = el.getBoundingClientRect();
    return [-21.5,21.5].some(dy => !el.contains(document.elementFromPoint(
      box.left + box.width/2, box.top + box.height/2 + dy)));

  }).map(el => el.id || el.textContent.trim().slice(0,20)) : [];
  if (scrollY !== savedY) scrollTo({top:savedY,behavior:'instant'});
  const rail = document.querySelector('.sidebar');
  return { pairs, small, overflow:document.documentElement.scrollWidth > innerWidth || !!(rail && rail.scrollWidth > rail.clientWidth) };
};
