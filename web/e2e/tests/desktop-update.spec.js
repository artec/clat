const {test,expect}=require('@playwright/test');
const {LIVE,hostInfo,openWorkbench}=require('../helpers/workbench');

test('desktop updates use the complete settings page and preserve the conversation draft',async({page},info)=>{
  const fs=require('node:fs'),path=require('node:path');
  await openWorkbench(page,hostInfo('success'));
  await page.fill('#prompt','Keep the draft while checking updates');
  await page.evaluate(()=>{
    window.desktopCalls=[];
    window.__TAURI__={event:{listen:async()=>()=>{}},core:{invoke:async(command)=>{
      window.desktopCalls.push(command);
      return {desktopVersion:'2.1.4',backendVersion:'2.1.4',hostVersion:'2.1.4',hostConnected:true,autoCheck:true};
    }}};
  });
  for (const script of ['update-controller.js', 'update-rail.js', 'bridge.js']) {
    const url = `${hostInfo('success').origin}/desktop-fixture/${script}`;
    await page.route(url, route => route.fulfill({contentType:'application/javascript',body:fs.readFileSync(path.resolve(__dirname,'../../../desktop/ui',script),'utf8')}));
    await page.addScriptTag({url});
  }
  await page.evaluate(()=>CLATDesktop.showSettings());
  await expect(page.locator('#settings-dialog')).toBeVisible();
  await expect(page.locator('#clat-desktop-settings')).toBeVisible();
  await expect(page.locator('#prompt')).toBeHidden();
  await page.locator('#clat-desktop-settings [data-action=check]').click();
  await expect.poll(()=>page.evaluate(()=>desktopCalls.includes('desktop_check_update'))).toBe(true);
  await expect(page.locator('#settings-dialog')).toBeVisible();
  await expect(page.locator('#prompt')).toBeHidden();

  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toHaveValue('Keep the draft while checking updates');
});

test('desktop installation lock protects actual workbench draft state and blocks late image selection',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await expect(page.locator('#prompt')).toBeEnabled(LIVE);
  const result=await page.evaluate(async()=>{
    window.__TAURI__={}; // Only enables the local lock event; no native commands are called.
    const fire=()=>window.dispatchEvent(new CustomEvent('clat-desktop-install-lock',{cancelable:true}));
    dom.prompt.value='未发送文字';const textAccepted=fire(),text=dom.prompt.value;
    dom.prompt.value='';state.draft.images.push({id:'held-image'});const imageAccepted=fire(),image=state.draft.images[0].id;
    state.draft.images=[];state.draft.sending=true;const sendingAccepted=fire();state.draft.sending=false;
    composerDrafts.set("other-session",{text:"other session draft",generation:1});const otherAccepted=fire();composerDrafts.delete("other-session");
    pendingTextSteering.set("not-claimed",{text:"held text"});const steeringAccepted=fire();pendingTextSteering.delete("not-claimed");
    state.composerDraftLoading=true;const loadingAccepted=fire();state.composerDraftLoading=false;
    const accepted=fire();const locked={input:dom.prompt.disabled,send:dom.send.disabled,attachment:dom['attachment-open'].disabled};
    await addDraftFiles([new File(['image'],'late.png',{type:'image/png'})]);
    const lateCount=state.draft.images.length;
    window.dispatchEvent(new Event('clat-desktop-install-unlock'));
    delete window.__TAURI__;
    return {textAccepted,text,imageAccepted,image,sendingAccepted,otherAccepted,steeringAccepted,loadingAccepted,accepted,locked,lateCount,unlocked:!dom.prompt.disabled&&!dom.send.disabled&&!dom['attachment-open'].disabled};
  });
  expect(result).toEqual({textAccepted:false,text:'未发送文字',imageAccepted:false,image:'held-image',sendingAccepted:false,otherAccepted:false,steeringAccepted:false,loadingAccepted:false,accepted:true,locked:{input:true,send:true,attachment:true},lateCount:0,unlocked:true});
});

test('ordinary browser pages cannot accidentally take a desktop update lock',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await page.evaluate(()=>window.dispatchEvent(new CustomEvent('clat-desktop-install-lock',{cancelable:true})));
  await expect(page.locator('#prompt')).toBeEnabled();
});

test('desktop reading preferences keep legacy choices until saved and reload on focus', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('clat.presentation.v1', JSON.stringify({ processView: 'expanded' }));
    window.sharedReading = { processView: null, showMessageTime: true };
    window.rejectReadingSave = false;
    window.__TAURI__ = { core: { invoke: async (command, args) => {
      if (command === 'desktop_locale') {
        const en = await fetch('/locales/en.json').then(response => response.json());
        return { locale: 'en', preference: 'system', catalogs: { en } };
      }
      if (command !== 'desktop_shared_settings') return;
      if (args?.edit) {
        if (window.rejectReadingSave) throw { key: 'common.error', args: { detail: 'fixture' } };
        window.sharedReading[args.edit.key] = args.edit.value;
      }
      return structuredClone(window.sharedReading);
    } } };
  });
  await openWorkbench(page, hostInfo('success'));
  await page.locator('#nav-settings').click({ timeout: 5_000 });
  await page.locator('[data-settings-category="appearance"]').click();
  const stamps = page.locator('input[name="showMessageTime"]');
  await expect(stamps).toBeVisible();
  await expect(page.locator('input[name="processView"][value="expanded"]')).toBeChecked();

  await page.evaluate(() => {
    window.sharedReading = { processView: 'summaries', showMessageTime: false };
    window.dispatchEvent(new Event('focus'));
  });
  await expect(stamps).not.toBeChecked();
  await expect(page.locator('input[name="processView"][value="summaries"]')).toBeChecked();

  await page.evaluate(() => { window.rejectReadingSave = true; });
  await stamps.click();
  await expect(page.locator('#reading-settings-error')).toContainText('fixture');
  await expect(stamps).not.toBeChecked();
  await page.evaluate(() => { window.rejectReadingSave = false; });
  await stamps.click();
  await expect(stamps).toBeChecked();
  expect(await page.evaluate(() => window.sharedReading.showMessageTime)).toBe(true);
});
