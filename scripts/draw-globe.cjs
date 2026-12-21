'use strict';
// 矢量母版只在开发时生成，客户端不联网、不读取地理数据。Natural Earth 1:110m Land 为公有领域数据。
// 重新生成：将 https://github.com/nvkelso/natural-earth-vector/blob/master/geojson/ne_110m_land.geojson
// 下载到 target 后运行 node scripts/draw-globe.cjs。固定摘要保证海岸线采样可复现。
const fs = require('node:fs');
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');
const input = fs.readFileSync('target/ne_110m_land.geojson');
assert.equal(createHash('sha256').update(input).digest('hex'),'9e0729ee253ca7d7a5c4ae9395fb1902264c5377c52e224d13dd85010e2835d9');
const areas = JSON.parse(input).features.flatMap(({geometry:g})=>g.type==='Polygon'?[g.coordinates]:g.coordinates);
function inside(ring,x,y) {
  let hit = false;
  for(let i=1;i<ring.length;i++) {
    const [a,b] = ring[i-1], [c,d] = ring[i];
    if ((b>y)!==(d>y) && x < a+(y-b)*(c-a)/(d-b)) hit = !hit;
  }
  return hit;
}
// 赤道视角的正射投影让纬线水平、经线关于中轴对称，所有端点严格落在球面边缘。
// 按屏幕格点反查经纬度，从而在边缘保留清晰的点间距，避免极区挤成实心色块。
const r=100, center=110, rad=Math.PI/180;
const latitudes=[],meridians=[],dots=[];
for (const angle of [-60,-40,-20,0,20,40,60]) {
  const y=(r*Math.sin(angle*rad)).toFixed(2), x=(r*Math.cos(angle*rad)).toFixed(2);
  latitudes.push(`M-${x} ${y}H${x}`);
}
for (const angle of [20,40,60]) meridians.push(`<ellipse rx="${(r*Math.sin(angle*rad)).toFixed(2)}" ry="100"/>`);
for(let y=-96;y<=96;y+=4) {
  let line='';
  for(let x=-96;x<=96;x+=4){
    if(x*x+y*y>98*98)continue;
    const phi=Math.asin(-y/r);
    const lon=(center+Math.asin(x/(r*Math.cos(phi)))/rad+540)%360-180;
    if(areas.some(([outer,...holes])=>inside(outer,lon,phi/rad)&&!holes.some(h=>inside(h,lon,phi/rad)))) line+=`M${x} ${y}h.01`;
  }
  if(line)dots.push(line);
}
// 两条航线共用一个起点。端点用投影函数计算，海岸线、网格与节点不会因缩放发生相对漂移。
const station=(lon,lat)=>[(r*Math.sin((lon-center)*rad)*Math.cos(lat*rad)).toFixed(2),(-r*Math.sin(lat*rad)).toFixed(2)];
const ports=[station(103.8,1.3),station(139.7,35.7),station(55.3,25.2),station(151.2,-33.9)];
const [hub,tokyo,dubai,sydney]=ports;
const paths=`M${dubai} Q-36 -54 ${hub} Q-1 -52 ${tokyo} M${hub} Q45 -7 ${sydney}`;
fs.writeFileSync('frontend/routes.svg',`<svg xmlns="http://www.w3.org/2000/svg" viewBox="-117 -115 234 230" fill="none">
  <!-- 由 scripts/draw-globe.cjs 生成。Natural Earth 海岸线，节点为装饰性示意。 -->
  <defs>
    <radialGradient id="sea" cx=".68" cy=".14" r=".9">
      <stop stop-color="#4cf1e3" stop-opacity=".38"/>
      <stop offset=".54" stop-color="#3994ff" stop-opacity=".36"/>
      <stop offset="1" stop-color="#092789" stop-opacity=".75"/>
    </radialGradient>
    <linearGradient id="light" x1=".8" y1="0" x2=".24" y2="1">
      <stop stop-color="#e4fffc"/><stop offset="1" stop-color="#8ac9ff" stop-opacity=".48"/>
    </linearGradient>
    <radialGradient id="aura">
      <stop stop-color="#5dfbea" stop-opacity=".9"/><stop offset="1" stop-color="#2abaff" stop-opacity="0"/>
    </radialGradient>
    <path id="routes" d="${paths}"/>
  </defs>
  <circle r="100" fill="url(#sea)" stroke="url(#light)" stroke-width="1.3"/>
  <g stroke="#dcf9ff" stroke-width=".72" opacity=".28">
    ${meridians.join('')}
    <path d="M0 -100V100${latitudes.join('')}"/>
  </g>
  <path d="${dots.join('\n    ')}" stroke="#c5f5ff" stroke-width="2.35" stroke-linecap="round" opacity=".86"/>
  <use href="#routes" stroke="#05488a" stroke-width="5" opacity=".35"/>
  <use href="#routes" stroke="#edffff" stroke-width="2.2"/>
  ${ports.map(([x,y],i)=>`<g transform="translate(${x} ${y})">
    <circle r="${i?13:20}" fill="url(#aura)"/>
    <circle r="${i?4:6}" fill="#56ffdc" stroke="white" stroke-width="2"/>
  </g>`).join('\n  ')}
</svg>
`);
