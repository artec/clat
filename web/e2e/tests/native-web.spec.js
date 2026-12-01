const {test,expect}=require('@playwright/test');
const {hostInfo,openWorkbench}=require('../helpers/workbench');

test('native Web settings save through Host without losing Chinese draft or exposing a stored credential',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await page.evaluate(()=>{dom.prompt.value='未发送的中文草稿';openSettings();});
  await page.locator('[data-settings-category="web"]').click();
  const panel=page.locator('[data-settings-panel="web"]');
  await expect(panel).toBeVisible();
  await panel.locator('input[type="password"]').fill('native-web-test-key-only');
  await panel.locator('button.primary').click();
  await expect(panel.locator('input[type="password"]')).toHaveValue('');
  const readSettings=()=>page.evaluate(()=>rpc('web.settings.get',{}));
  await expect.poll(async()=> (await readSettings()).credential_set).toBe(true);
  const view=await readSettings();
  expect(view.search_available).toBe(true);
  expect(view.credential_set).toBe(true);
  expect(JSON.stringify(view)).not.toContain('native-web-test-key-only');
  for(const locale of ['zh-Hans','zh-Hant','en']){
    await page.evaluate(async(locale)=>{await CLATI18n.setLanguage(locale);},locale);
    await expect(panel).toBeVisible();
    await expect(page.locator('#prompt')).toHaveValue('未发送的中文草稿');
  }
  await panel.locator('input[type="checkbox"]').last().check();
  await panel.locator('button.primary').click();
  await expect.poll(()=>page.evaluate(async()=> (await rpc('web.settings.get',{})).credential_set)).toBe(false);
  expect(await page.evaluate(async()=> (await rpc('web.settings.get',{})).search_available)).toBe(true);
});
