'use strict';
const assert=require('node:assert/strict');
// 使用隔离的示例后端操作，既验证请求范围，也确保断开按钮不会误操作相邻连接。
module.exports=async page=>{
  const radio=name=>page.getByRole('radio',{name,exact:true});
  await radio('固定端口').click();
  await page.locator('#historyRows').getByText('20001',{exact:true}).waitFor({timeout:3000});
  assert.equal(await page.locator('#historyScope').isDisabled(),true);
  for(const [name,text] of [['订阅','个人网络'],['节点','香港 01 · 个人网络'],['应用','Safari']]){
    await radio(name).click();
    await page.locator('#historyRows').getByText(text,{exact:true}).waitFor({timeout:3000});
  }
  assert.equal(await page.locator('#historyScope').inputValue(),'all');
  await radio('本月').click();
  await page.locator('.daily-series>div').nth(17).waitFor({timeout:3000});
  await page.locator('#pauseHistory').click();
  await page.getByRole('button',{name:'继续记录'}).click({timeout:3000});
  await page.locator('[data-view=connections]').click();
  // 等待首个真实快照，避免网络响应稍慢时把空列表当作筛选结果。
  await page.locator('.live-row').first().waitFor({timeout:4000});
  await page.locator('#protocolFilter').selectOption('UDP');
  assert.equal(await page.locator('.live-row').count(),1);
  await page.locator('#protocolFilter').selectOption('');
  await page.locator('#connectionFilter').fill('mail');
  assert.equal(await page.locator('.live-row').count(),1);
  await page.locator('.live-row').click();
  assert.match(await page.locator('#detailBody').innerText(),/office.example/);
  await page.keyboard.press('Escape');
  await page.locator('#connectionFilter').fill('');
  await page.locator('#showFailures').click();
  assert.match(await page.locator('#detailBody').innerText(),/连接超时/);
  await page.locator('#dismissDetail').click();
  await radio('多端口代理').click();
  await page.locator('.live-row').first().getByText('固定端口 :20001').waitFor({timeout:4000});
  const requests=[];
  const record=r=>{if(r.url().endsWith('/api/monitor'))requests.push(r.postDataJSON())};
  // 移动鼠标期间计时器仍允许正常轮询。界面确认悬停后再统计，避免误算上一次请求。
  await page.locator('.live-row').first().hover();
  await page.locator('#liveStatus').filter({hasText:'悬停中'}).waitFor({timeout:3000});
  page.on('request',record);
  try{
    await page.evaluate(()=>pollConnections());
    assert.equal(requests.filter(r=>r.action==='list').length,0);
    await page.locator('[data-cut="connection-2"]').click();
    await page.locator('[data-cut="connection-2"]').waitFor({state:'hidden',timeout:3000});
    assert.deepEqual(requests.filter(r=>r.action==='close'),[{scope:'ports',action:'close',id:'connection-2'}]);
  }finally{page.off('request',record);}
};

// 由端口显示脚本在独立的中英文页面中调用。沿用同一组用量，让不同单位、
// 不同字号和断开按钮宽度都参与比较；不修改官网截图使用的示例响应。
module.exports.checkNumbers=async (page,layouts,sizes)=>{
  await page.click('[data-view=connections]');
  await page.locator('.live-row').first().waitFor();
  await page.click('#pauseLive');
  await page.evaluate(values=>{
    liveData.connections.forEach((entry,i)=>{
      entry.download=values[i];
      entry.upload=values.at(-1-i);
    });
    liveData.ended=[{...liveData.connections[0],id:'ended',endedBy:Date.now()}];
    liveData.failures[0].id='timeout';
  },sizes);
  await page.click('#requestState [data-state=all]');
  await page.selectOption('#liveOrder','download');
  assert.equal(await page.locator('.connection').first().locator('.live-bytes b').textContent(),'↓ 1024 TB');
  assert.equal(await page.locator('[data-status=failed] .live-bytes').textContent(),'—');
  assert.equal(await page.locator('[data-status=ended] .live-bytes small').count(),2);
  for(const view of ['connections','history']){
    if(view==='history'){
      await page.click('[data-view=history]');
      await page.locator('.history-row').first().waitFor();
      await page.evaluate(values=>{
        const totals=historic.totals;
        totals.upload=0;
        totals.download=values.reduce((sum,n)=>sum+n,0);
        totals.apps=Object.fromEntries(values.map((value,i)=>['App '+i,value]));
        renderHistory();
      },sizes);
      assert.equal(await page.locator('.history-row>small:last-of-type').first().textContent(),'100.0%');
      assert.equal(await page.locator('.history-row strong').last().textContent(),'9 B');
    }
    for(const [width,font] of layouts){
      await page.setViewportSize({width,height:840});
      const issues=await page.evaluate(async ({view,font})=>{
        document.documentElement.style.setProperty('--ui-size',font+'px');
        await document.fonts.ready;
        await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
        const live=view==='connections', violations=[];
        const all=selector=>[...document.querySelectorAll(selector)];
        // 普通连接、结束记录的下载与上传单位要共用同一条起始线。
        const units=all((live?'.live-bytes':'.history-row')+' .byte-unit');
        const starts=units.map(el=>el.getBoundingClientRect().left);
        if(units.length!==(live?12:5)||Math.max(...starts)-Math.min(...starts)>1)violations.push(['units',starts]);
        const cells=live?'#connectionRows,.connection,.live-row,.live-bytes,.live-bytes>*':
          '#historyRows,.history-row,.history-row>small,.history-row strong';
        for(const el of all(cells)){
          if(el.scrollWidth>el.clientWidth+1)violations.push([el.className,el.scrollWidth,el.clientWidth]);
        }
        return violations;
      },{view,font});
      assert.deepEqual(issues,[],view+' '+width+' / '+font+'px '+JSON.stringify(issues));
    }
    if(view==='history'){
      await page.evaluate(()=>{
        Object.assign(historic.totals,{apps:{},download:0,upload:0});
        renderHistory();
      });
      const empty=page.locator('#historyRows>.empty-state');
      assert.ok(await empty.evaluate(el=>Math.abs(el.clientWidth-el.parentElement.clientWidth)<=1));
    }
  }
};
