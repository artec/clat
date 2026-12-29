const { test, expect } = require('@playwright/test');
const { LIVE, hostInfo, openWorkbench, fetchBrowserRequest } = require('../helpers/workbench');

test('picker filters built-ins by route and can switch to custom profiles', async ({ page }) => {
  await page.route('**/api/model.settings.get', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.current.preset = 'glm-5.3-flash';
    body.value.active_profile = null;
    body.value.current.vendor = 'GLM';
    body.value.current.model = 'glm-5.3-flash';
    body.value.current.image_input = true;
    await route.fulfill({ response, json: body });
  });
  await openWorkbench(page, hostInfo('success'));
  await page.click('#model-picker-trigger');
  const popup = page.locator('#model-picker');
  await expect(popup).toBeVisible(LIVE);
  await expect(page.locator('#model-picker-current')).toContainText('GLM · GLM 5.3 Flash');
  await expect(page.locator('#model-picker-current .vision-capability')).toHaveCount(1);
  const activeVisionModel = page.locator('#model-picker-list .model-choice[aria-checked="true"]');
  await expect(activeVisionModel).toContainText('GLM 5.3 Flash');
  await expect(activeVisionModel.locator('.model-choice-vision')).toBeVisible();
  await page.locator('#model-picker-sources [data-model-source="OpenCode Go"]').click();
  const choices = page.locator('#model-picker-list').getByRole('radio');
  await expect(choices.filter({ hasText: 'DeepSeek V4 Pro' })).toBeVisible();
  await expect(activeVisionModel).toBeHidden();
  await page.locator('#model-picker-custom').click();
  await expect(page.locator('#model-picker-sources')).toBeVisible();
  await page.locator('#model-picker-builtins').click();
  await expect(page.locator('#model-picker-sources')).toBeVisible();
  await expect(page.locator('#model-picker-key')).toBeHidden();
  await expect(page.locator('#model-picker-manage')).toBeVisible();
});

test('the selected OpenCode Go preset remains reachable in the model list', async ({ page }) => {
  await page.route('**/api/model.settings.get', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.active_profile = null;
    body.value.current.preset = 'opencode-grok-4.7';
    body.value.current.model = 'grok-4.7';
    body.value.current.vendor = 'OpenCode';
    body.value.current.image_input = true;
    await route.fulfill({ response, json: body });
  });
  await openWorkbench(page, hostInfo('success'));
  await page.click('#model-picker-trigger');
  await expect(page.locator('#model-picker-current')).toContainText('OpenCode · Grok 4.7');
  const selected = page.locator('#model-picker-list').getByRole('radio').filter({ hasText: 'Grok 4.7' });
  await expect(selected).toHaveAttribute('aria-checked', 'true');
  for (const viewport of [{ width: 1280, height: 720 }, { width: 504, height: 700 }]) {
    await page.setViewportSize(viewport);
    await selected.click({ trial: true });
    await expect(selected).toBeInViewport();
  }
});

test('thinking selection stays stable while the Host saves and refreshes', async ({ page }) => {
  let savedLevel = 'high';
  let finishSave;
  const pendingSave = new Promise(resolve => { finishSave = resolve; });
  await page.route('**/api/model.settings.get', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.current.thinking_levels = ['low', 'high', 'max'];
    body.value.current.thinking_level = savedLevel;
    await route.fulfill({ response, json: body });
  });
  await page.route('**/api/workbench.info', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.model.thinking_level = savedLevel;
    await route.fulfill({ response, json: body });
  });
  await page.route('**/api/model.overrides.set', async route => {
    expect(route.request().postDataJSON()).toMatchObject({
      field: 'thinking_level', state: 'set', value: 'max',
    });
    await pendingSave;
    savedLevel = 'max';
    await route.fulfill({ json: { ok: true, value: {} } });
  });
  await openWorkbench(page, hostInfo('success'));
  await page.click('#model-picker-trigger');
  const slider = page.locator('#model-thinking');
  await expect(slider).toHaveValue('1');
  await slider.press('End');
  await expect(slider).toHaveAttribute('data-saving', '');
  // Switching modes re-renders the picker while the backend still reports the
  // old value. Neither that render nor a Host refresh may rewind the preview.
  await page.locator('#model-picker-custom').click();
  await page.locator('#model-picker-builtins').click();
  await expect(slider).toHaveValue('2');
  await expect(page.locator('#model-thinking-value')).toHaveText(/max/i);
  finishSave();
  await expect(slider).not.toHaveAttribute('data-saving', '', LIVE);
  await expect(slider).toBeEnabled(LIVE);
  await expect(slider).toHaveValue('2');
  await expect(page.locator('#model-picker-label')).toContainText('max');
  await expect(page.locator('#model-thinking-ticks > span[data-current="true"]')).toHaveCount(1);
});

test('thinking preview rolls back after a rejected save', async ({ page }) => {
  await page.route('**/api/model.settings.get', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.current.thinking_levels = ['low', 'high', 'max'];
    body.value.current.thinking_level = 'high';
    await route.fulfill({ response, json: body });
  });
  await page.route('**/api/model.overrides.set', async route => {
    await route.fulfill({ json: { ok: false, error: { message: 'Override rejected' } } });
  });
  await openWorkbench(page, hostInfo('success'));
  await page.click('#model-picker-trigger');
  const slider = page.locator('#model-thinking');
  await expect(slider).toHaveValue('1');
  await slider.press('End');
  await expect(page.locator('#model-picker-error')).not.toHaveText('', LIVE);
  await expect(slider).toBeEnabled(LIVE);
  await expect(slider).toHaveValue('1', LIVE);
  await expect(page.locator('#model-thinking-ticks > span[data-current="true"]')).toHaveCount(1);
});

test('thinking intensity exposes the range of levels returned by the Host', async ({ page }) => {
  await page.route('**/api/model.settings.get', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.current.thinking_levels = ['low', 'medium', 'high', 'max'];
    body.value.current.thinking_level = 'medium';
    await route.fulfill({ response, json: body });
  });
  await openWorkbench(page, hostInfo('success'));
  await page.click('#model-picker-trigger');
  const slider = page.locator('#model-thinking');
  await expect(slider).toHaveValue('1');
  await expect(page.locator('#model-thinking-ticks > span')).toHaveCount(4);
  await expect(slider).toHaveAttribute('min', '0');
  await expect(slider).toHaveAttribute('max', '3');
  await slider.press('End');
  await expect(slider).toHaveValue('3');
  await expect(page.locator('#model-thinking-ticks > span[data-current="true"]')).toHaveCount(1);
});
