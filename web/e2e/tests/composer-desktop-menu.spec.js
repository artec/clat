const { test, expect } = require('@playwright/test');
const fs = require('node:fs');
const path = require('node:path');
const { LIVE, hostInfo, openWorkbench } = require('../helpers/workbench');

const bridge = fs.readFileSync(path.resolve(__dirname, '../../../desktop/ui/bridge.js'), 'utf8');

async function openDesktopWorkbench(page) {
  const entry = hostInfo('success');
  await page.addInitScript(() => {
    window.__TAURI__ = {
      event: { listen: async () => () => {} },
      core: { invoke: async () => ({ desktopVersion: 'test', hostConnected: true }) },
    };
  });
  await openWorkbench(page, entry);
  const url = `${entry.origin}/desktop-fixture/bridge.js`;
  await page.route(url, route => route.fulfill({ contentType: 'application/javascript', body: bridge }));
  await page.addScriptTag({ url });
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: entry.origin });
  return entry;
}

async function openComposerMenu(page, keepSelection = false) {
  if (keepSelection) {
    await page.locator('#prompt').evaluate(node => {
      node.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true, cancelable: true, button: 2, clientX: 24, clientY: 24,
      }));
    });
  } else {
    await page.locator('#prompt').click({ button: 'right' });
  }
  return page.locator('[data-composer-edit-menu]');
}

test('desktop composer right-click paste inserts clipboard text like Ctrl+V', async ({ page }) => {
  await openDesktopWorkbench(page);
  await page.fill('#prompt', 'keep ');
  await page.evaluate(() => {
    const prompt = document.querySelector('#prompt');
    prompt.setSelectionRange(prompt.value.length, prompt.value.length);
  });
  await page.evaluate(() => navigator.clipboard.writeText('pasted from the menu'));
  const menu = await openComposerMenu(page);
  await expect(menu).toBeVisible();
  await menu.locator('[data-action="paste"]').click();
  await expect(page.locator('#prompt')).toHaveValue('keep pasted from the menu', LIVE);
});

test('desktop composer right-click paste stages a clipboard image like Ctrl+V', async ({ page }) => {
  await openDesktopWorkbench(page);
  await page.click('.project-group:has(#session-list) [data-action=new-project-session]');
  await expect(page.locator('#send')).toBeEnabled(LIVE);
  const image = fs.readFileSync(path.resolve(__dirname, '../../icons/icon-192.png')).toString('base64');
  await page.evaluate(async (bytes) => {
    const binary = atob(bytes);
    const data = new Uint8Array(binary.length);
    for (let index = 0; index < binary.length; index += 1) data[index] = binary.charCodeAt(index);
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': new Blob([data], { type: 'image/png' }) })]);
  }, image);
  const menu = await openComposerMenu(page);
  await expect(menu).toBeVisible();
  await menu.locator('[data-action="paste"]').click();
  await expect(page.locator('.attachment-chip')).toHaveCount(1, LIVE);
});

test('desktop composer cut copy and select-all edit the draft from the right-click menu', async ({ page }) => {
  await openDesktopWorkbench(page);
  await page.fill('#prompt', 'alpha beta');
  await page.evaluate(() => document.querySelector('#prompt').setSelectionRange(0, 5));
  let menu = await openComposerMenu(page, true);
  await expect(menu).toBeVisible();
  await menu.locator('[data-action="copy"]').click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('alpha');
  await expect(page.locator('#prompt')).toHaveValue('alpha beta');

  await page.evaluate(() => document.querySelector('#prompt').setSelectionRange(0, 5));
  menu = await openComposerMenu(page, true);
  await expect(menu).toBeVisible();
  await menu.locator('[data-action="cut"]').click();
  await expect(page.locator('#prompt')).toHaveValue(' beta');
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toBe('alpha');

  menu = await openComposerMenu(page);
  await expect(menu).toBeVisible();
  await menu.locator('[data-action="select-all"]').click();
  expect(await page.evaluate(() => {
    const prompt = document.querySelector('#prompt');
    return prompt.value.slice(prompt.selectionStart, prompt.selectionEnd);
  })).toBe(' beta');
});

test('ordinary browser composer keeps the system context menu and does not open the desktop edit menu', async ({ page }) => {
  await openWorkbench(page, hostInfo('success'));
  const prevented = await page.evaluate(() => {
    const prompt = document.querySelector('#prompt');
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2 });
    prompt.dispatchEvent(event);
    return event.defaultPrevented;
  });
  expect(prevented).toBe(false);
  await expect(page.locator('[data-composer-edit-menu]')).toHaveCount(0);
});

test('desktop still suppresses the WebView context menu outside the composer edit menu', async ({ page }) => {
  await openDesktopWorkbench(page);
  const prevented = await page.evaluate(() => {
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, button: 2 });
    document.body.dispatchEvent(event);
    return event.defaultPrevented;
  });
  expect(prevented).toBe(true);
  await expect(page.locator('[data-composer-edit-menu]')).toHaveCount(0);
});
