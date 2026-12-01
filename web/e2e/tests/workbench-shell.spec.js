const { test, expect } = require('@playwright/test');
const { LIVE, hostInfo, openWorkbench, openWorkbenchTool, fetchBrowserRequest, createWorkbenchConversation } = require('../helpers/workbench');

test('a fresh backend connection opens Computer Use before any manual reload', async ({ page }) => {
  const entry = hostInfo('workbench');
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  // Desktop opens a new document with the new Host instance and this fragment.
  await page.goto(`${entry.origin}/?host=fixture-replacement#/settings/computer-use`);
  await expect(page.locator('#landing')).toBeHidden(LIVE);
  await expect(page.locator('#conn-status')).toHaveAttribute('data-state', 'live', LIVE);
  const settings = page.locator('[data-settings-panel="computer-use"]');
  await expect(settings).toBeVisible();
  await expect(settings.locator('[data-action="refresh-accessibility"]')).toBeVisible();
  expect(errors).toEqual([]);
});

test('Computer Use refreshes a connected Windows Host without requesting macOS access', async ({ page }) => {
  const entry = hostInfo('workbench');
  let desktop = 'locked';
  const commands = [];
  await page.route('**/api/workbench.info', async route => {
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    body.value.builtin_availability['builtin.native_ui'] = { enabled: true };
    await route.fulfill({ response, json: body });
  });
  await page.route('**/api/command.run', async route => {
    const { command } = route.request().postDataJSON();
    if (!command.startsWith('/ui-consents')) return route.continue();
    commands.push(command);
    await route.fulfill({ json: { ok: true, value: {
      kind: 'ui_consents', system: { platform: 'windows', desktop }, consents: [],
    } } });
  });
  await page.goto(`${entry.origin}/#/settings/computer-use`);
  const settings = page.locator('[data-settings-panel="computer-use"]');
  await expect(settings.locator('[data-system-status="windows_locked"]')).toBeVisible(LIVE);
  await expect(settings.locator('[data-action="request-accessibility"]')).toBeHidden();
  desktop = 'ready';
  await settings.locator('[data-action="refresh-accessibility"]').click();
  await expect(settings.locator('[data-system-status="windows_ready"]')).toBeVisible(LIVE);
  expect(commands.length).toBeGreaterThanOrEqual(2);
  expect(new Set(commands)).toEqual(new Set(['/ui-consents']));
});

test('resources and the conversation files tool share the open editor and unsaved changes', async ({ page }) => {
  const fs = require('node:fs'), path = require('node:path');
  await openWorkbench(page, hostInfo('workbench'));
  const root = await page.evaluate(async () => (await rpc('workbench.info', {})).project.root);
  const file = path.join(root, 'global-extension-example.md');
  fs.writeFileSync(file, 'Original on disk');
  try {
    const editor = page.locator('#file-browser');
    const resources = page.locator('#resources-dialog');
    const content = editor.locator('.cm-content');
    await page.fill('#prompt', 'Unsent conversation draft');
    await page.click('#nav-resources');
    await expect(resources.locator('#file-browser')).toBeVisible();
    await editor.getByRole('searchbox').fill('global-extension-example');
    await editor.getByRole('treeitem',{name:'global-extension-example.md'}).click();
    await expect(editor.locator('.editor-markdown-preview')).toContainText('Original on disk', LIVE);
    await editor.locator('[data-md-mode="source"]').click();
    await expect(content).toContainText('Original on disk', LIVE);
    await content.fill('Unsaved in the shared editor');
    const section=resources.locator('#resource-section');
    for(const value of ['materials','bookmarks']){
      await section.click();
      await page.locator(`[role=menuitem][data-action=${value}]`).click();
      await expect(editor).toBeHidden();
    }
    await section.click();
    await page.locator('[role=menuitem][data-action=files]').click();
    await expect(content).toHaveText('Unsaved in the shared editor');

    await page.click('#nav-workbench');
    await openWorkbenchTool(page, 'files-open');
    await expect(page.locator('#workspace-tool-host #file-browser')).toBeVisible();
    await expect(content).toHaveText('Unsaved in the shared editor');
    expect(await editor.count()).toBe(1);
    expect(fs.readFileSync(file,'utf8')).toBe('Original on disk');
    await content.press('ControlOrMeta+s');
    await expect.poll(()=>fs.readFileSync(file,'utf8'),LIVE).toBe('Unsaved in the shared editor');

    await page.click('#nav-resources');
    await expect(resources.locator('#file-browser')).toBeVisible();
    await expect(content).toHaveText('Unsaved in the shared editor');
    await page.click('#nav-workbench');
    await expect(page.locator('#prompt')).toHaveValue('Unsent conversation draft');
  } finally { fs.rmSync(file, { force: true }); }
});

test('resources collapses expanded directories from the file actions menu', async ({ page }) => {
  const fs = require('node:fs'), path = require('node:path');
  await openWorkbench(page, hostInfo('workbench'));
  const root = await page.evaluate(async () => (await rpc('workbench.info', {})).project.root);
  const folder = path.join(root, 'resources-collapse-fixture');
  fs.mkdirSync(folder);
  fs.writeFileSync(path.join(folder, 'nested.md'), 'Nested file');
  try {
    await page.click('#nav-resources');
    const resources = page.locator('#resources-dialog');
    const directory = resources.getByRole('treeitem', { name: 'resources-collapse-fixture' });
    await directory.click();
    const nested = resources.getByRole('treeitem', { name: 'nested.md' });
    await expect(nested).toBeVisible(LIVE);
    await resources.locator('.resource-section-row').hover();
    const more = resources.locator('.resource-section-actions [aria-haspopup="menu"]');
    await more.click();
    await expect(more).toHaveAttribute('aria-expanded', 'true');
    await page.locator('[role="menuitem"][data-action="collapse_all"]').click();
    await expect(more).toBeFocused();
    await expect(directory).toHaveAttribute('aria-expanded', 'false');
    await expect(nested).toBeHidden();
  } finally {
    fs.rmSync(folder, { recursive: true, force: true });
  }
});

test('completed replies open project files and let users copy paths and preview URLs', async ({ page }) => {
  const fs = require('node:fs'), path = require('node:path');
  const entry = hostInfo('workbench');
  await openWorkbench(page, entry);
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  const root = await page.evaluate(async () => (await rpc('workbench.info', {})).project.root);
  const directory = 'reply-artifact-fixture';
  const bare = 'application-breadcrumbs.js';
  const relative = `${directory}/${bare}`;
  const absolute = path.join(root, relative);
  const preview = entry.origin + '/reply_preview?view=latest';
  const localHost = 'http://127.0.0.1:2691/';
  const otherRoot = root + '-other';
  fs.mkdirSync(path.dirname(absolute));
  fs.writeFileSync(absolute, 'File made by the reply');
  try {
    await page.evaluate(({relative, bare, preview, localHost, otherRoot}) => {
      // Replay can deliver the transcript before the project metadata.
      const metadata = state.workbench;
      state.workbench = null;
      const reply = addAssistantMessage();
      reply.node.dataset.replyFixture = 'true';
      reply.appendBody(`File \`${relative}\`. Preview (${preview}).\n\nLocal Host: \`${localHost}\`\n\n[Outside](<${otherRoot}/other file.pdf>)`
        + `\n\n| Item | Result |\n| --- | --- |\n| Filename | \`${bare}\` |\n\n- Capability \`builtin.development\`\n- Unresolved \`./missing-from-reply.js\``);
      reply.finishBody();
      state.workbench = metadata;
    }, {relative, bare, preview, localHost, otherRoot});
    const reply = page.locator('[data-reply-fixture]');
    const fileLink = reply.getByRole('button', {name:relative, exact:true});
    const urlLink = reply.getByRole('button', {name:preview, exact:true});
    const menu = page.getByRole('menu');
    const action = key => menu.locator(`[data-action="${key}"]`);
    const clipboard = () => page.evaluate(() => navigator.clipboard.readText());

    await expect(fileLink).toBeVisible(LIVE);
    for (const reference of [bare, 'builtin.development', './missing-from-reply.js']) {
      await expect(reply.getByText(reference, {exact:true})).toBeVisible();
      await expect(reply.getByRole('button', {name:reference, exact:true})).toHaveCount(0);
    }
    for (const link of [fileLink, urlLink]) {
      await link.click({ button: 'right' });
      await expect(menu).toBeHidden();
      // Chromium may select a word for its own context menu.
      await page.evaluate(() => window.getSelection()?.removeAllRanges());
      await expect(page.locator('.selection-quote')).toBeHidden();
      await link.press('Shift+F10');
      await expect(menu).toBeHidden();
    }

    await urlLink.press('Enter');
    await action('copy_url').click();
    await expect.poll(clipboard).toBe(preview);
    await page.context().route(preview, route => route.fulfill({body:'Preview service'}));
    await urlLink.click();
    const popupEvent = page.waitForEvent('popup');
    await action('open_in_browser').click();
    const popup = await popupEvent;
    await expect(popup).toHaveURL(preview);
    await popup.close();

    await page.evaluate(() => {
      globalThis.CLATDesktop = {openInBrowser: url => { globalThis.replyOpenedUrl = url; }};
    });
    await reply.getByRole('button', {name:localHost, exact:true}).click();
    await action('open_in_browser').click();
    await expect.poll(() => page.evaluate(() => globalThis.replyOpenedUrl)).toBe(localHost);
    await page.evaluate(() => { delete globalThis.CLATDesktop; });

    await reply.getByRole('button', {name:'Outside'}).click({button:'right'});
    await expect(action('open_file')).toBeDisabled();
    await expect(action('copy_path')).toBeDisabled();
    await action('copy_absolute_path').click();
    await expect.poll(clipboard).toBe(path.join(otherRoot, 'other file.pdf'));

    await fileLink.click();
    await action('copy_path').click();
    await expect.poll(clipboard).toBe(relative);
    await fileLink.click();
    await action('copy_absolute_path').click();
    await expect.poll(clipboard).toBe(absolute);
    await fileLink.click();
    await action('open_file').click();
    await expect(page.locator('#file-browser .cm-content')).toHaveText('File made by the reply', LIVE);
  } finally { fs.rmSync(path.dirname(absolute), {recursive:true, force:true}); }
});

test('right-clicking a reply link dismisses the quote and allows a new selection', async ({ page }) => {
  const fs = require('node:fs'), path = require('node:path');
  await openWorkbench(page, hostInfo('workbench'));
  const root = await page.evaluate(async () => (await rpc('workbench.info', {})).project.root);
  const file = path.join(root, 'quote-menu-fixture.md');
  fs.writeFileSync(file, 'Documentation');
  try {
    await page.evaluate(file => {
      handleReplay({
        type: 'assistant_message', seq: 991992,
        text: `[Providers](<${file}>)

A sentence worth quoting.`,
      });
    }, file);
    const reply = page.locator('.msg.assistant[data-seq="991992"]');
    const link = reply.getByRole('button', {name:'Providers'});
    const quote = page.locator('.selection-quote');
    const menu = page.getByRole('menu');
    const selectText = locator => locator.evaluate(node => {
      const range = document.createRange();
      range.selectNodeContents(node);
      window.getSelection().removeAllRanges();
      window.getSelection().addRange(range);
      document.dispatchEvent(new Event('selectionchange'));
    });

    await expect(link).toBeVisible(LIVE);
    await selectText(link);
    await expect(quote).toBeVisible();
    await link.click({button:'right'});
    await expect(menu.locator('[data-action="copy_path"]')).toBeVisible();
    // Reproduce WebKit delivering a word selection after the context menu opens.
    await selectText(link);
    await expect(quote).toBeHidden({timeout:1500});
    await page.keyboard.press('Escape');
    await expect(menu).toBeHidden();
    await selectText(link);
    await expect(quote).toBeHidden({timeout:1500});

    const paragraph = reply.getByText('A sentence worth quoting.', {exact:true});
    await paragraph.dispatchEvent('pointerdown', {button:0, pointerType:'mouse'});
    await selectText(paragraph);
    await expect(quote).toBeVisible();
    await quote.click();
    await expect(page.locator('#prompt')).toHaveValue(/> A sentence worth quoting\./);
  } finally { fs.rmSync(file, {force:true}); }
});

test('application toolbar history returns between features without losing their work', async ({ page }) => {
  await openWorkbench(page, hostInfo('workbench'));
  const query = 'retained navigation query';
  await createWorkbenchConversation(page, query);
  await page.fill('#prompt', 'Retain through toolbar history');
  await page.click('#nav-history');
  const search = page.locator('#history-dialog .navigation-sidebar input[type="search"]');
  const hit = page.locator('#history-dialog .history-results .navigation-row').filter({ hasText: query });
  await expect(hit).toBeVisible(LIVE);
  await search.fill(query);
  const searched = page.waitForResponse(response =>
    response.url().endsWith('/api/history.search') && response.request().postDataJSON()?.query === query);
  await search.press('Enter');
  await searched;
  await expect(hit).toBeVisible(LIVE);
  await page.click('#nav-settings');
  await page.click('#application-back');
  await expect(search).toBeVisible();
  await expect(search).toHaveValue(query);
  await expect(hit).toBeVisible();
  await page.click('#application-forward');
  await expect(page.locator('#settings-dialog')).toBeVisible();
  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toHaveValue('Retain through toolbar history');
});

test('feature pages own their content without exposing conversation-only controls', async ({ page }) => {
  await openWorkbench(page, hostInfo('workbench'));
  await page.fill('#prompt', 'Preserve the conversation while using another feature');
  const before = await page.evaluate(() => state.selectionGeneration);
  for (const id of ['nav-history', 'nav-resources', 'nav-tasks', 'nav-extensions', 'nav-settings', 'nav-help']) {
    await page.click('#' + id);
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await expect(page.locator('#' + id)).toBeFocused();
    await expect(page.locator('.project-group:has(#session-list) [data-action=new-project-session]')).toBeHidden();
    await expect(page.locator('#session-search')).toBeHidden();
    await expect(page.locator('#prompt')).toBeHidden();
  }
  // Keyboard navigation retains its position, and Tab can still enter the page.
  await page.locator('#nav-help').focus(); await page.keyboard.press('Enter');
  await expect(page.locator('#nav-help')).toBeFocused();
  await page.keyboard.press('Tab');
  expect(await page.evaluate(() => document.querySelector('#help-dialog').contains(document.activeElement))).toBe(true);
  await page.click('#nav-workbench');
  await expect(page.locator('.project-group:has(#session-list) [data-action=new-project-session]')).toBeVisible();
  await expect(page.locator('#prompt')).toHaveValue('Preserve the conversation while using another feature');
  expect(await page.evaluate(() => state.selectionGeneration)).toBe(before);
});

test('resources quote a checked project snapshot back into the retained conversation draft', async ({ page }) => {
  const fs = require('node:fs'), path = require('node:path');
  await openWorkbench(page, hostInfo('workbench'));
  const root = await page.evaluate(async () => (await rpc('workbench.info', {})).project.root);
  const file = path.join(root, 'resource-architecture-example.md');
  fs.writeFileSync(file, 'Original resource snapshot');
  try {
    await page.fill('#prompt', 'Keep this draft');
    await page.click('#nav-resources');
    const editor = page.locator('#resources-dialog #file-browser');
    const row = editor.getByRole('treeitem',{name:'resource-architecture-example.md'});
    await editor.getByRole('searchbox').fill('resource-architecture-example');
    await row.click();
    await expect(editor.locator('.editor-markdown-preview')).toContainText('Original resource snapshot', LIVE);
    await row.click({button:'right'});
    await page.locator('[role=menuitem][data-action=quote]').click();
    await expect(page.locator('#prompt')).toBeVisible();
    await expect(page.locator('#prompt')).toHaveValue(/Keep this draft[\s\S]*Original resource snapshot/);
    fs.writeFileSync(file, 'Later disk edit');
    await expect(page.locator('#prompt')).not.toHaveValue(/Later disk edit/);
  } finally { fs.rmSync(file, { force: true }); }
});

test('workbench navigation and side review preserve the unsent conversation draft', async ({page}, info) => {
  await page.emulateMedia({colorScheme:'dark',reducedMotion:'reduce'});
  await openWorkbench(page, hostInfo('workbench'));
  await page.fill('#prompt', 'Keep this conversation draft');
  await page.click('#project-list-toggle');
  await expect(page.locator('#nav-settings')).toBeVisible();
  await page.click('#nav-settings');
  await expect(page.locator('#settings-dialog')).toBeVisible();
  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toBeVisible();
  await page.click('#nav-settings');
  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toHaveValue('Keep this conversation draft');
  await page.click('#composer-add');
  await page.click('#add-project-file');
  await expect(page.locator('#file-browser')).toBeVisible();
  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toHaveValue('Keep this conversation draft');
  await page.click('#nav-tasks');
  await expect(page.locator('#jobs-dialog')).toBeVisible();
  await page.selectOption('#task-type','schedules');
  await expect(page.locator('#jobs-dialog')).toBeVisible();
  await page.goBack();
  await expect(page.locator('#jobs-dialog')).toBeVisible();
  await page.goForward();
  await expect(page.locator('#jobs-dialog')).toBeVisible();
  await page.click('#nav-workbench');
  await expect(page.locator('#prompt')).toHaveValue('Keep this conversation draft');
});

test('plan mode in the add menu changes core policy without sending or clearing the draft', async ({page}) => {
  await openWorkbench(page, hostInfo('workbench'));
  await page.fill('#prompt', 'Do not send this');
  const messages = await page.locator('.msg.user').count();
  const before = await page.evaluate(async () => (await rpc('workflow.details', {})).plan_mode);
  await page.click('#composer-add');
  await page.click('#add-plan');
  await expect.poll(() => page.evaluate(async () => (await rpc('workflow.details', {})).plan_mode), LIVE).toBe(!before);
  await expect(page.locator('#prompt')).toHaveValue('Do not send this');
  await page.locator('.application-toolbar [data-action="inspector"]').click();
  const progress = page.locator('#context-plan');
  const toggle = progress.locator('.work-progress-toggle');
  const body = progress.locator('.work-progress-body');
  await expect(body).toBeVisible();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect(body).toBeHidden();
  await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(body).toBeVisible();
  await page.click('#composer-add');

  await page.click('#add-plan');
  await expect.poll(() => page.evaluate(async () => (await rpc('workflow.details', {})).plan_mode), LIVE).toBe(before);
  await expect(page.locator('#prompt')).toHaveValue('Do not send this');
  await expect(page.locator('.msg.user')).toHaveCount(messages);
});

test('pending requests switch and collapse without losing answers or the regular draft', async ({page},info) => {
  await openWorkbench(page, hostInfo('workbench'));
  await page.fill('#prompt','Regular unsent draft');
  await page.evaluate(() => {
    for (const id of ['first','second']) onQuestionNotice({kind:'question_requested',payload:{rpc_id:id,
      question:{question:id,options:[],allow_custom:true}}});
  });
  const first = page.locator('.question-card[data-rpc-id="first"]');
  const second = page.locator('.question-card[data-rpc-id="second"]');
  await expect(first).toBeVisible();
  await first.locator('textarea').fill('Answer one');
  await page.click('#interaction-next');
  await expect(second).toBeVisible();
  await second.locator('textarea').fill('Answer two');
  await page.click('#interaction-collapse');
  await expect(second).toBeHidden();
  await page.click('#interaction-collapse');
  await expect(second.locator('textarea')).toHaveValue('Answer two');
  await page.click('#interaction-previous');
  await expect(first.locator('textarea')).toHaveValue('Answer one');
  await expect(page.locator('#prompt')).toHaveValue('Regular unsent draft');
  expect(await page.evaluate(() => window.dispatchEvent(new CustomEvent('clat-desktop-action-request',{cancelable:true,detail:{action:'open'}})))).toBe(false);

  await page.evaluate(() => onQuestionNotice({kind:'question_resolved',payload:{rpc_id:'first'}}));
  await expect(second).toBeVisible();
  await expect(page.locator('#transcript .question-card[data-rpc-id="first"]')).toHaveClass(/resolved/);
  await page.evaluate(() => onQuestionNotice({kind:'question_requested',payload:{rpc_id:'automatic',automatic_session_id:'scheduled-session',
    question:{question:'Scheduled request',options:[],allow_custom:true}}}));
  await page.click('#interaction-next');
  await page.click('#interaction-origin');
  await expect(page.locator('#jobs-dialog')).toBeVisible();
  await page.locator('.schedule-interactions .interaction-anchor').click();
  await expect(page.locator('.question-card[data-rpc-id="automatic"]')).toBeVisible();
  await expect(page.locator('#prompt')).toHaveValue('Regular unsent draft');
});

test('a late mode-change failure cannot overwrite the newly selected conversation', async ({page}) => {
  await openWorkbench(page, hostInfo('workbench'));
  const selection = await page.evaluate(() => state.selectionGeneration);
  let release, started;
  const held = new Promise(resolve => { release = resolve; });
  const requestStarted = new Promise(resolve => { started = resolve; });
  await page.route('**/api/workflow.action', async route => {
    started(); await held;
    await route.fulfill({status:503,body:'late mode failure'});
  });
  try {
    await page.click('#composer-add');
    await page.click('#add-plan');
    await requestStarted;
    await page.click('.project-group:has(#session-list) [data-action=new-project-session]');
    await expect.poll(() => page.evaluate(() => state.selectionGeneration),LIVE).not.toBe(selection);
    await page.fill('#prompt','New conversation draft');
    await page.click('#composer-add');
    const response = page.waitForResponse(reply => reply.url().endsWith('/api/workflow.action'));
    release();
    await response;
    await expect(page.locator('#add-plan')).toBeEnabled(LIVE);
    await expect(page.locator('#run-state')).toBeEmpty();
    await expect(page.locator('#prompt')).toHaveValue('New conversation draft');
  } finally { release(); }
});

test('composer creates a Goal and controls the same durable objective after pausing and switching', async ({page}) => {
  await openWorkbench(page, hostInfo('long-stream'));
  const selection = await page.evaluate(() => state.selectionGeneration);
  await page.click('.project-group:has(#session-list) [data-action=new-project-session]');
  await expect.poll(() => page.evaluate(() => state.selectionGeneration), LIVE).not.toBe(selection);
  const facts = () => page.evaluate(() => rpc('workflow.details', {}));
  // The timed test Host uses classic permissions. Its Plan mode requires
  // a materialized session, unlike the production workbench's fresh composer.
  await page.fill('#prompt', 'Seed a conversation for Plan mode');
  await page.click('#send');
  await expect.poll(async () => {
    const value = await facts(); return Boolean(value.session) && !value.busy;
  }, LIVE).toBe(true);
  const objective = '保留路径 src/example.rs\n核对第二行的结果';
  const bar = page.locator('#composer-goal-bar');
  const pause = page.locator('#composer-goal-pause');
  const start = page.locator('#composer-goal-start');
  const remove = page.locator('#composer-goal-remove');

  await page.click('#composer-add');
  await page.click('#add-plan');
  await expect.poll(async () => (await facts()).plan_mode, LIVE).toBe(true);
  await page.click('#composer-add');
  await page.click('#add-goal');
  expect((await facts()).plan_mode).toBe(true);
  expect((await facts()).goal.goal).toBeNull();
  await expect(page.locator('#composer-plan-toggle[data-mode="goal"]')).toBeVisible(LIVE);
  await page.fill('#prompt', objective);
  await page.locator('#prompt').press('Enter');
  await expect(bar).toContainText('src/example.rs', LIVE);
  const objectiveMessages = page.locator('.msg.user').filter({hasText:'核对第二行的结果'});
  await expect(objectiveMessages).toHaveCount(1, LIVE);
  await expect(objectiveMessages).not.toContainText('<goal_round>');
  await expect(page.locator('#prompt')).toHaveValue('', LIVE);
  await expect(pause).toBeEnabled(LIVE);
  const created = await facts();
  expect(created.plan_mode).toBe(false);
  expect(created.goal.goal.objective).toBe(objective);
  expect(created.goal.goal.limits.maxTokens).toBe(0);
  expect(created.goal.armed).toBe(true);

  await pause.click();
  await expect(start).toBeEnabled(LIVE);
  await expect.poll(async () => (await facts()).goal.goal.phase, LIVE).toBe('paused');
  const pausedRevision = (await facts()).goal.goal.revision;
  await page.click('.project-group:has(#session-list) [data-action=new-project-session]');
  await expect(bar).toBeHidden(LIVE);
  await page.locator(`[data-session-id="${created.session}"] .session-item`).click();
  await expect(bar).toContainText('src/example.rs', LIVE);
  await expect(start).toBeEnabled(LIVE);
  // Hold back the displayed revision while the real Host advances the goal.
  let staleSnapshot = true;
  let liveRevision = pausedRevision;
  await page.route('**/api/workflow.details', async route => {
    if (!staleSnapshot) return route.continue();
    const response = await fetchBrowserRequest(route);
    const body = await response.json();
    const goal = body.value?.goal?.goal;
    if (goal?.id !== created.goal.goal.id || goal.roundsStarted < 2) return route.fulfill({ response });
    liveRevision = goal.revision;
    goal.revision = pausedRevision;
    return route.fulfill({ response, json: body });
  });
  await start.click();
  await expect(pause).toBeEnabled(LIVE);
  await expect.poll(async () => (await facts()).goal.goal.roundsStarted, LIVE).toBe(2);
  expect((await facts()).goal.goal.id).toBe(created.goal.goal.id);
  await expect(objectiveMessages).toHaveCount(1, LIVE);
  await expect(page.locator('.msg.user')).toHaveCount(2, LIVE);

  const clearGoal = page.locator('dialog.clat-dialog[open]');
  await remove.click();
  await expect(clearGoal).toBeVisible(LIVE);
  await clearGoal.locator('[data-role="cancel"]').click();
  expect((await facts()).goal.goal.id).toBe(created.goal.goal.id);
  expect(liveRevision).toBeGreaterThan(pausedRevision);
  await remove.click();
  await expect(clearGoal).toBeVisible(LIVE);
  expect((await facts()).busy).toBe(true);
  staleSnapshot = false;
  const clearResponse = page.waitForResponse(response => response.url().endsWith('/api/workflow.action') &&
    response.request().postDataJSON()?.intent?.verb === 'clear');
  await clearGoal.locator('[data-role="accept"]').click();
  const receipt = await (await clearResponse).json();
  expect(receipt.ok, JSON.stringify(receipt.error)).toBe(true);
  await expect(bar).toBeHidden(LIVE);
  await expect.poll(async () => {
    const value = await facts(); return [value.goal.goal, value.busy];
  }, LIVE).toEqual([null, false]);
  await page.reload();
  await expect(page.locator('#conn-status')).toHaveAttribute('data-state', 'live', LIVE);
  await expect(bar).toBeHidden();
  expect((await facts()).goal.goal).toBeNull();
  await expect(objectiveMessages).toHaveCount(1, LIVE);
});

test('goal result renders Markdown while retaining its text', async ({page}) => {
  await openWorkbench(page, hostInfo('success'));
  await page.evaluate(async () => {
    await rpc('command.run', {command:'/goal create Review the result'});
    const original = rpc;
    rpc = async (method, params) => {
      const value = await original(method, params);
      if (method === 'workflow.details' && value.goal?.goal) {
        value.goal.goal.lastResult = '## Summary\n\n**Done**\n\n| File | Result |\n| --- | --- |\n| src/main.rs | verified |';
      }
      return value;
    };
    document.getElementById('workflow-open').click();
  });
  const result = page.locator('#workflow-details .workflow-result');
  await expect(result.locator('strong')).toHaveText('Done', LIVE);
  await expect(result.locator('table')).toContainText('src/main.rs');
});

test('approving a plan links it to the existing paused goal instead of creating a new one', async ({page}) => {
  await openWorkbench(page, hostInfo('success'));
  await createWorkbenchConversation(page, 'Open a conversation to replan');
  const facts = () => page.evaluate(() => rpc('workflow.details', {}));
  await expect.poll(async () => {
    const value = await facts(); return Boolean(value.session) && !value.busy;
  }, LIVE).toBe(true);

  const {goal, doc} = await page.evaluate(async () => {
    await rpc('command.run', {command:'/goal create Keep the original objective'});
    await rpc('command.run', {command:'/goal pause'});
    await rpc('command.run', {command:'/plan on'});
    const value = await rpc('workflow.details', {});
    const doc = await rpc('workflow.action', {
      operationId:crypto.randomUUID(), session:value.session, expectedVersion:value.version,
      expectedGeneration:value.generation,
      intent:{action:'save_plan',id:null,revision:0,text:'# Revised approach\n\nValidate the same objective.'},
    });
    return {goal:value.goal.goal, doc};
  });
  await openWorkbenchTool(page, 'workflow-open');
  await page.locator('#workflow-details [data-action="approve_for_goal"]').click();
  await expect.poll(async () => {
    const value = await facts();
    return value.documents.find(item => item.id === doc.id && item.revision === doc.revision)?.goal_id;
  }, LIVE).toBe(goal.id);
  const continued = await facts();
  expect(continued.goal.goal.id).toBe(goal.id);
  expect(continued.goal.goal.objective).toBe(goal.objective);
  expect(continued.goal.goal.limits).toEqual(goal.limits);
  expect(continued.plan_mode).toBe(false);
  await page.evaluate(() => rpc('run.cancel', {}));
  await expect.poll(async () => (await facts()).busy, LIVE).toBe(false);
});

test('Companion utility saves a handoff queue and the Goal row applies it', async ({page}) => {
  await openWorkbench(page, hostInfo('long-stream'));
  await page.evaluate(async () => {
    for (const [name, endpoint] of [['Handoff B', 'https://api.deepseek.com'], ['Handoff C', 'https://api.kimi.com/coding/v1']]) {
      await rpc('model.profile.save', {name, model:name, protocol:'open_ai_compatible',
        endpoint, request_path:'/chat/completions', api_key:'fixture-key'});
    }
  });
  await page.click('#nav-settings');
  await page.click('[data-settings-category="utility"]');
  await page.click('#goal-handoff-settings');
  const dialog = page.locator('dialog[data-kind=edit]');
  const add = dialog.getByRole('button', {name:'Add to queue'});
  for (const name of ['Handoff B', 'Handoff C']) {
    await dialog.locator('select').selectOption('profile:' + name);
    await add.click();
  }
  await dialog.locator('li').filter({hasText:'Handoff C'}).getByRole('button', {name:'Move up'}).click();
  await dialog.locator('input[type=number]').fill('15');
  await dialog.locator('textarea').fill('Continue with the targeted test.');
  await dialog.locator('[data-role=accept]').click();
  await expect(page.locator('#goal-handoff-settings-status')).toBeVisible(LIVE);
  const savedOrder = page.locator('#goal-handoff-settings-order li');
  await expect(savedOrder).toHaveCount(2);
  await expect(savedOrder.first()).toContainText('Handoff C');
  await expect(page.locator('#goal-handoff-settings-summary')).toContainText('15%');
  await page.click('#nav-workbench');
  const selection = await page.evaluate(() => state.selectionGeneration);
  await page.click('.project-group:has(#session-list) [data-action=new-project-session]');
  await expect.poll(() => page.evaluate(() => state.selectionGeneration), LIVE).not.toBe(selection);
  await page.click('#composer-add');
  await page.click('#add-goal');
  await page.fill('#prompt', 'Finish the handoff regression');
  await page.locator('#prompt').press('Enter');
  const timer = page.locator('#composer-goal-timer');
  const handoffStatus = page.locator('#composer-goal-handoff-status');
  await expect(handoffStatus).toBeHidden();
  await expect(timer).toHaveAttribute('data-running', 'true', LIVE);
  const initialDuration = await timer.locator('time').getAttribute('datetime');
  await expect(timer.locator('time')).not.toHaveAttribute('datetime', initialDuration, LIVE);
  await page.locator('#composer-goal-details').click();
  const goalHandoff = page.locator('#workflow-details [data-action=goal-handoff]');
  await expect(goalHandoff).toHaveAttribute('data-configured', 'false');
  await goalHandoff.click();
  await expect(dialog.locator('select')).toHaveValue('pause');
  await dialog.locator('[data-role=accept]').click();
  await expect.poll(
    () => page.evaluate(async () => (await rpc('workflow.details', {})).busy),
    LIVE
  ).toBe(false);
  await expect(timer).toHaveAttribute('data-running', 'false', LIVE);
  await goalHandoff.click();
  await dialog.locator('select').selectOption('apply');
  await dialog.locator('[data-role=accept]').click();
  const goalFacts = () => page.evaluate(async () => (await rpc('workflow.details', {})).goal.goal?.handoff || null);
  await expect.poll(goalFacts, LIVE).toMatchObject({threshold:15, note:'Continue with the targeted test.',
    routes:[expect.any(Object), {profile:'Handoff C'}, {profile:'Handoff B'}]});
  await expect(goalHandoff).toHaveAttribute('data-configured', 'true', LIVE);
  await page.click('#nav-workbench');
  await expect(handoffStatus).toBeVisible(LIVE);
  await handoffStatus.click();
  await dialog.locator('select').selectOption('remove');
  await dialog.locator('[data-role=accept]').click();
  await expect.poll(goalFacts, LIVE).toBeNull();
  await expect(handoffStatus).toBeHidden(LIVE);
  await page.locator('#composer-goal-details').click();
  await expect(goalHandoff).toHaveAttribute('data-configured', 'false', LIVE);
  await page.click('#nav-settings');
  await page.click('[data-settings-category="utility"]');
  await expect(savedOrder.first()).toContainText('Handoff C', LIVE);
  await expect(page.locator('#goal-handoff-settings-summary')).toContainText('15%');
});
