const {test,expect}=require('@playwright/test');
const {hostInfo,openWorkbench,addWorkbenchProject,LIVE}=require('../helpers/workbench');
const fs=require('node:fs'),os=require('node:os'),path=require('node:path');

async function prompts(page){
  await page.click('#nav-settings');
  await page.click('[data-settings-category=prompts]');
  await expect(page.locator('.prompt-overview')).toBeVisible(LIVE);
}
const link = '[data-prompt-id="builtin.reply_links:clat:reply-links"]';
const action = key => '[data-prompt-action="'+key+'"]';
const snapshot = page => page.evaluate(()=>rpc('prompt.settings.get',{}));

test('system prompts honor the effective scope, custom text and original previews',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await prompts(page);
  await expect(page.locator('[data-settings-category=permissions]')).toHaveCount(0);
  const initial=await snapshot(page);
  for(const lang of ['zh-Hans','zh-Hant','en']){
    const title=await page.evaluate(async language=>{await CLATI18n.setLanguage(language);return CLATI18n.t('prompts.links');},lang);
    await expect(page.locator(link+' strong')).toHaveText(title);
    expect(await page.locator(link+' pre').textContent()).toBe(initial.entries.find(e=>e.id.includes('reply_links')).preview);
  }
  const item=page.locator(link);
  await item.locator('summary').click();
  expect(await item.locator('pre').textContent()).toBe(initial.entries.find(e=>e.id.includes('reply_links')).preview);
  await item.locator('input').click();
  await expect(item.locator(action('inherit'))).toBeVisible();
  const disabled=await snapshot(page);
  expect(disabled.summary.saved_by_disabled_tokens).toBe(initial.summary.total_prompt_tokens-disabled.summary.total_prompt_tokens);
  expect(disabled.summary.saved_by_disabled_tokens).toBeGreaterThan(0);
  await item.locator(action('inherit')).click();
  await expect(item.locator('input')).toBeChecked();
  await page.click(action('user'));
  await expect(page.locator('.prompt-body')).not.toHaveAttribute('inert','');
  await page.click(action('add'));
  const form=page.locator('.prompt-editor');
  const raw='请保留格式\n<script>hello</script>  ';
  await form.locator('input:not([type=checkbox])').fill('Tone');
  await form.locator('textarea').fill(raw);
  await form.locator(action('save')).click();
  const row=page.locator('[data-prompt-id^="custom:user:"]').filter({hasText:'Tone'});
  await row.locator('summary').click();
  expect(await row.locator('pre').textContent()).toBe(raw);
  await expect(row.locator('script')).toHaveCount(0);
  await row.locator(action('edit')).click();
  await form.locator('textarea').fill('Updated');
  await form.locator(action('save')).click();
  await expect(row.locator('pre')).toHaveText('Updated');
  await page.click(action('project'));
  await expect(row.locator(action('edit'))).toHaveCount(0);
  await row.locator('input').click();
  await expect(row.locator(action('inherit'))).toBeVisible();
  await page.click(action('user'));
  await expect(row.locator('input')).toBeChecked();
  await row.locator(action('delete')).click();
  await page.click('.clat-dialog [data-role=accept]');
  await expect(row).toHaveCount(0);
  expect((await snapshot(page)).summary.total_prompt_tokens).toBe(initial.summary.total_prompt_tokens);
});

test('system prompts reject stale writes, ignore late reads and clear drafts on navigation',async({page})=>{
  await openWorkbench(page,hostInfo('workbench'));
  await prompts(page);
  const original=await snapshot(page);
  const id=original.entries.find(e=>e.id.includes('reply_links')).id;
  const save=(rev,value)=>page.evaluate(({id,rev,value})=>rpc('prompt.settings.save',{scope:'user',expectedRevision:rev,action:{type:'set_enabled',id,enabled:value}}),{id,rev,value});
  const other=await save(original.revision,false);
  await page.locator(link+' input').click();
  await expect(page.locator('.prompt-notice.error')).toBeVisible();
  await expect(page.locator(link+' input')).not.toBeChecked();
  expect((await snapshot(page)).revision).toBe(other.revision);
  let release;
  const delayed=new Promise(resolve=>{release=resolve;});
  const pending=page.waitForRequest('**/api/prompt.settings.get');
  await page.route('**/api/prompt.settings.get',async route=>{
    await delayed;
    await route.fulfill({json:{ok:true,value:other}});
  },{times:1});
  await page.click(action('refresh')); await pending;
  await save(other.revision,true);
  await page.click(action('user'));
  await expect(page.locator(link+' input')).toBeChecked();
  const reply=page.waitForResponse('**/api/prompt.settings.get');
  release(); await reply;
  await page.click(action('add'));
  await expect(page.locator(link+' input')).toBeChecked();
  await page.fill('.prompt-editor textarea','A private draft');
  await page.click('[data-settings-category=models]');
  await page.click('[data-settings-category=prompts]');
  await expect(page.locator('.prompt-overview')).toBeVisible();
  await expect(page.locator('.prompt-editor')).toHaveCount(0);
  const directory=fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(),'clat-prompts-')));
  try {
    await page.click(action('add'));
    await page.fill('.prompt-editor textarea','Another private draft');
    await addWorkbenchProject(page,directory);
    await prompts(page);
    await expect(page.locator('.prompt-editor')).toHaveCount(0);
    expect((await snapshot(page)).project_label).toBe(path.basename(directory));
  } finally {fs.rmSync(directory,{recursive:true,force:true});}
});

test('system prompts ignore late saves and clear drafts across connection changes',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await prompts(page);
  const original=await snapshot(page);
  const entry=original.entries.find(row=>row.id.includes('reply_links'));
  const checked=entry.effective_enabled;
  entry.effective_enabled=!checked;
  let release;
  const delayed=new Promise(resolve=>{release=resolve;});
  const pending=page.waitForRequest('**/api/prompt.settings.save');
  await page.route('**/api/prompt.settings.save',async route=>{
    await delayed;
    await route.fulfill({json:{ok:true,value:original}});
  },{times:1});
  await page.click(link+' input');
  await pending;
  const connection=state=>page.locator('#conn-status').evaluate((node,state)=>{
    node.dataset.state=state;
    node.dispatchEvent(new Event('clat:connection-state'));
  },state);
  await connection('reconnecting');
  await expect(page.locator('.prompt-overview')).toHaveCount(0);
  await connection('live');
  await expect(page.locator(link+' input')).toBeChecked({checked});
  await page.click(action('add'));
  await page.fill('.prompt-editor textarea','New draft');
  const reply=page.waitForResponse('**/api/prompt.settings.save');
  release(); await reply;
  await expect(page.locator('.prompt-editor textarea')).toHaveValue('New draft');
  await connection('reconnecting');
  await expect(page.locator('.prompt-editor')).toHaveCount(0);
  await connection('live');
  await expect(page.locator(link+' input')).toBeChecked({checked});
});

test('system prompts show composer inspection and update results', async ({page})=>{
  await openWorkbench(page,hostInfo('success'));
  const id='builtin.reply_links:clat:reply-links';
  const notices=page.locator('.content-notice');
  const submit=async command=>{
    const count=await notices.count();
    await page.fill('#prompt',command);
    await page.click('#send');
    await expect(notices).toHaveCount(count+1);
    await expect(notices.last()).toContainText(id);
    const view=await snapshot(page);
    await expect(notices.last()).toContainText(String(view.summary.total_prompt_tokens));
    return view.entries.find(row=>row.id===id);
  };
  expect((await submit('/prompt')).effective_enabled).toBe(true);
  expect((await submit('/prompt disable '+id)).project_override).toBe(false);
  expect((await submit('/prompt reset '+id)).project_override).toBeNull();
  const label=await page.evaluate(async()=>{
    await CLATI18n.setLanguage('zh-Hans');
    return CLATI18n.t('prompts.title');
  });
  await expect(notices.last()).toHaveAttribute('aria-label',label);
});

test('system prompts retain new and edited snippets on conflict until explicit retry',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await prompts(page);
  const id='builtin.reply_links:clat:reply-links';
  const form=page.locator('.prompt-editor');
  const title=form.locator('input:not([type=checkbox])');
  const body=form.locator('textarea');
  const enabled=form.locator('input[type=checkbox]');
  const row=page.locator('[data-prompt-id^="custom:project:"]').filter({hasText:'Conflict draft'});
  for (const editing of [false,true]) {
    if (editing) await row.locator(action('edit')).click();
    else await page.click(action('add'));
    const name=editing?'Conflict draft edited':'Conflict draft new';
    const raw=name+'\n原始正文  ';
    await title.fill(name);
    await body.fill(raw);
    await enabled.setChecked(editing);
    const original=await snapshot(page);
    const other=await page.evaluate(({revision,id,editing})=>rpc('prompt.settings.save',{
      scope:'project',expectedRevision:revision,action:{type:'set_enabled',id,enabled:editing},
    }),{revision:original.revision,id,editing});
    await form.locator(action('save')).click();
    await expect(page.locator('.prompt-notice.error')).toBeVisible();
    await expect(title).toHaveValue(name);
    await expect(body).toHaveValue(raw);
    await expect(enabled).toBeChecked({checked:editing});
    expect((await snapshot(page)).revision).toBe(other.revision);
    const retry=page.waitForRequest('**/api/prompt.settings.save');
    await form.locator(action('save')).click();
    expect((await retry).postDataJSON().expectedRevision).toBe(other.revision);
    await expect(form).toHaveCount(0);
    await expect(row.locator('strong')).toHaveText(name);
    await expect(row.locator('input')).toBeChecked({checked:editing});
    expect(await row.locator('pre').textContent()).toBe(raw);
    await expect(page.locator(link+' input')).toBeChecked({checked:editing});
  }
  await row.locator(action('delete')).click();
  await page.click('.clat-dialog [data-role=accept]');
  await expect(row).toHaveCount(0);
});

test('system prompts cancel after conflict displays the other edit without saving the draft',async({page})=>{
  await openWorkbench(page,hostInfo('success'));
  await prompts(page);
  await page.click(action('add'));
  const form=page.locator('.prompt-editor');
  await form.locator('input:not([type=checkbox])').fill('Local edit');
  await form.locator('textarea').fill('Unsaved');
  const revision=(await snapshot(page)).revision;
  const other=await page.evaluate(revision=>rpc('prompt.settings.save',{
    scope:'project',expectedRevision:revision,
    action:{type:'upsert_custom',title:'Remote edit',text:'Existing',enabled:true},
  }),revision);
  await form.locator(action('save')).click();
  await expect(page.locator('.prompt-notice.error')).toBeVisible();
  await form.locator(action('cancel')).click();
  await expect(form).toHaveCount(0);
  expect((await snapshot(page)).revision).toBe(other.revision);
  const row=page.locator('[data-prompt-id^="custom:project:"]').filter({hasText:'Remote edit'});
  await expect(row.locator('pre')).toHaveText('Existing');
  await row.locator(action('delete')).click();
  await page.click('.clat-dialog [data-role=accept]');
  await expect(row).toHaveCount(0);
});
