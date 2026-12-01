const {test,expect}=require('@playwright/test');
const path=require('path');
const {hostInfo,openWorkbench,LIVE}=require('../helpers/workbench');
test('round followups preserve the draft and cannot generate twice for a completed run',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await expect(page.locator('#prompt')).toBeEnabled(LIVE);
  await page.locator('#prompt').fill('Explain this example');await page.locator('#send').click();
  await expect(page.locator('.followup-choice').first()).toBeVisible(LIVE);
  const reference=await page.evaluate(async()=>({seq:(await rpc('workbench.info',{})).session.committed_seq,
    followups:await rpc('prompt.followups',{action:'read',run_id:'',expected_selection_generation:state.selectionGeneration})}));
  expect(reference.followups.items.length).toBeLessThanOrEqual(3);
  await page.locator('#prompt').fill('Keep my draft');
  await page.setInputFiles('#attachment-input',path.resolve(__dirname,'../../icons/icon-192.png'));
  const images=await page.evaluate(()=>state.draft.images.map(image=>image.id));
  expect(images.length).toBeGreaterThan(0);
  const chosen=await page.locator('.followup-choice').first().textContent();await page.locator('.followup-choice').first().click();
  await expect(page.locator('#prompt')).toHaveValue('Keep my draft\n\n'+chosen);
  expect(await page.evaluate(()=>state.draft.images.map(image=>image.id))).toEqual(images);
  const after=await page.evaluate(async(run)=>({seq:(await rpc('workbench.info',{})).session.committed_seq,
    followups:await rpc('prompt.followups',{action:'generate',run_id:run,expected_selection_generation:state.selectionGeneration})}),reference.followups.run_id);
  expect(after.seq).toBe(reference.seq);expect(after.followups.items).toEqual(reference.followups.items);
  const times=await page.evaluate(()=>[...dom.transcript.querySelectorAll('.msg[data-seq]')].map(node=>({seq:Number(node.dataset.seq),time:Number(node.dataset.time),
    expected:state.history.outline.find(item=>String(item.seq)===node.dataset.seq)?.time_ms})));
  expect(times.length).toBeGreaterThan(0);for(const time of times){expect(time.time).toBe(time.expected);expect(time.time).toBeGreaterThan(0);}
});
test('usage reads do not change the selected conversation or its draft and side modules retain that draft',async({page})=>{
  await openWorkbench(page,hostInfo('workbench'));await page.locator('#prompt').fill('draft for review');
  const before=await page.evaluate(async()=>{const info=await rpc('workbench.info',{});return info.session;});
  await page.locator('#context-usage').click();await expect(page.locator('.usage-popover')).toBeVisible();
  const stats=await page.evaluate(()=>rpc('conversation.stats',{}));
  expect(stats.context.used).toBeGreaterThanOrEqual(0);expect(stats.allowance).toHaveProperty('status');
  await page.keyboard.press('Escape');
  await expect(page.locator('.usage-popover')).toBeHidden();
  await page.locator('#inspector-toggle').click();
  await page.locator('#context-files-open').click();await expect(page.locator('#file-browser')).toBeVisible(LIVE);
  await page.locator('#context-overview-open').click();await expect(page.locator('#context-files-open')).toBeVisible();
  await expect(page.locator('#prompt')).toHaveValue('draft for review');
  const after=await page.evaluate(async()=>{const info=await rpc('workbench.info',{});return info.session;});
  expect(after.id).toBe(before.id);expect(after.committed_seq).toBe(before.committed_seq);
});

test('output speed gauge stays icon-only, scales to session peak, and opens its detail popover',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await page.evaluate(()=>CLATI18n.setLanguage('en'));
  const trigger=page.locator('#output-speed');
  const popover=page.locator('.speed-popover');
  await expect(trigger).toBeVisible(LIVE);
  expect((await trigger.textContent()).trim()).toBe('');

  // 输出速率仪表盘与左侧上下文圆环外径（18x18）及描边粗细（1.5px）严格 1:1 一致。
  const ringBox=await page.locator('#context-usage .context-ring').boundingBox();
  const gaugeBox=await page.locator('#output-speed .speed-gauge').boundingBox();
  expect(ringBox).toBeTruthy();
  expect(gaugeBox).toBeTruthy();
  expect(Math.round(gaugeBox.width)).toBe(Math.round(ringBox.width));
  expect(Math.round(gaugeBox.height)).toBe(Math.round(ringBox.height));
  const strokes=await page.evaluate(()=>({
    ctx:getComputedStyle(document.querySelector('#context-usage .context-ring-track')).strokeWidth,
    spd:getComputedStyle(document.querySelector('#output-speed .speed-gauge-track')).strokeWidth,
  }));
  expect(strokes.ctx).toBe('1.5px');
  expect(strokes.spd).toBe('1.5px');

  await trigger.click();
  await expect(popover).toBeVisible();
  await expect(page.locator('.speed-popover [data-i18n-key="experience.speed_state_idle"]')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(popover).toBeHidden();

  await page.locator('#prompt').fill('Measure speed telemetry');
  await page.locator('#send').click();
  await expect.poll(()=>trigger.getAttribute('data-ratio'),LIVE).toBe('100');
  await trigger.click();
  await expect(popover).toBeVisible();
  await expect(popover).toContainText('tok/s');
  await expect(popover).toContainText('100% of session peak');
  await page.keyboard.press('Escape');
  await expect(popover).toBeHidden();

  // 刷新页面后，会话级持久化速率统计应从会话日志自动恢复，不退回初始态。
  await page.reload();
  await expect(page.locator('#output-speed')).toBeVisible(LIVE);
  await expect.poll(()=>page.locator('#output-speed').getAttribute('data-ratio'),LIVE).toBe('100');
  const persistedStats=await page.evaluate(()=>rpc('conversation.stats',{}));
  expect(persistedStats.output_speed?.request_count).toBeGreaterThanOrEqual(1);
  await page.locator('#output-speed').click();
  await expect(page.locator('.speed-popover')).toBeVisible();
  await expect(page.locator('.speed-popover')).toContainText('tok/s');
  await expect(page.locator('.speed-popover')).toContainText('100% of session peak');
  await page.keyboard.press('Escape');
  await expect(page.locator('.speed-popover')).toBeHidden();

  // 运行态语义色与输入框流光同现同隐：空闲为默认 --text-soft，流光点亮时切换精确语义色，结束后完整恢复 --text-soft。
  await page.mouse.move(0, 0);
  const resolveToken=token=>page.evaluate(name=>{
    const probe=document.createElement('span');
    probe.style.color=`var(${name})`;
    document.body.append(probe);
    const value=getComputedStyle(probe).color;
    probe.remove();
    return value;
  },token);
  const readTint=()=>page.evaluate(()=>{
    const ctx=document.getElementById('context-usage');
    const spd=document.getElementById('output-speed');
    return {
      ctxColor:getComputedStyle(ctx).color,
      spdColor:getComputedStyle(spd).color,
      ctxTone:ctx.getAttribute('data-tone'),
      spdTone:spd.dataset.tone,
    };
  });
  const idleExpected=await resolveToken('--text-soft');
  const toneVar={ normal:'--accent', warning:'--warning', critical:'--danger', fast:'--success', steady:'--accent', slow:'--warning' };
  await page.evaluate(()=>{ document.getElementById('composer-shell').dataset.beamActive='false'; });
  await expect.poll(async()=>{
    const now=await readTint();
    return now.ctxColor===idleExpected && now.spdColor===idleExpected;
  },LIVE).toBe(true);

  const tones=await readTint();
  expect(tones.ctxTone).toBeTruthy();
  expect(tones.spdTone).toBeTruthy();
  const ctxActiveExpected=await resolveToken(toneVar[tones.ctxTone]);
  const spdActiveExpected=await resolveToken(toneVar[tones.spdTone]);

  await page.evaluate(()=>{ document.getElementById('composer-shell').dataset.beamActive='true'; });
  await expect.poll(async()=>{
    const now=await readTint();
    return now.ctxColor===ctxActiveExpected && now.spdColor===spdActiveExpected;
  },LIVE).toBe(true);

  await page.evaluate(()=>{ document.getElementById('composer-shell').dataset.beamActive='false'; });
  await expect.poll(async()=>{
    const now=await readTint();
    return now.ctxColor===idleExpected && now.spdColor===idleExpected;
  },LIVE).toBe(true);
});
