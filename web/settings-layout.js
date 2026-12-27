/* Settings presentation only. Existing controls retain their owners and save paths. */
const settingsUi = key => CLATI18n.msg('settings_ui.' + key);
let settingsLayout = null;

function settingsControlRow(title, control, description) {
  const row = el('label', 'settings-row'), copy = el('span', 'settings-row-copy');
  copy.append(el('strong', '', title));
  if (description) copy.append(el('small', '', description));
  row.append(copy, control);
  return row;
}

function settingsGroup(host, title, accessory) {
  const section = el('section', 'settings-group-block'), card = el('div', 'settings-card');
  const label = el('h4', '', title);
  if (accessory) {
    const heading = el('div', 'settings-group-heading');
    heading.append(label, accessory);
    section.append(heading);
  } else section.append(label);
  section.append(card);
  host.append(section);
  return card;
}

function decorateSettingsPanel(section) {
  let header = section.querySelector(':scope > .settings-section-header');
  if (!header) {
    header = section.querySelector(':scope > div.settings-copy') || el('header', 'settings-copy');
    header.classList.add('settings-section-header');
    if (!header.querySelector('h2,h3')) {
      const title = section.querySelector(':scope > h2,:scope > h3');
      header.prepend(title || el('h2', '', () => settingsCategoryLabel(section.dataset.settingsPanel)));
    }
    section.prepend(header);
  }
  let line = header.querySelector('.settings-title-line');
  if (!line) {
    line=el('div','settings-title-line');
    const title=header.querySelector('h2,h3');
    title.querySelectorAll('.section-kicker').forEach(node=>node.remove());
    line.append(title);header.prepend(line);
  }
  let scope=header.querySelector('.page-scope')||section.querySelector(':scope > .page-scope');
  scope ||= el('span','page-scope');
  CLATI18n.bind(scope,'textContent',()=>settingsScope(section.dataset.settingsPanel));line.append(scope);
  for(const node of section.querySelectorAll(':scope > .page-scope'))node.remove();
  const intro=section.querySelector(':scope > p.settings-note,:scope > p:not([class])');
  if(intro&&!header.querySelector(':scope > p'))header.append(intro);
  const description={terminal:'terminal_description',git:'git_description',desktop:'desktop_description'}[section.dataset.settingsPanel];
  if(description&&!header.querySelector(':scope > p:not(.page-scope)'))header.append(el('p','',()=>settingsUi(description)));
}

function decorateDesktopSettings(section, panel) {
  decorateSettingsPanel(section);
  panel.querySelector('#clat-desktop-auto')?.classList.add('settings-switch');
}

function installSettingsLayout() {
  const page = dom['settings-dialog'], nav = page.querySelector('.settings-nav');
  const content = page.querySelector('.settings-content'), header = page.querySelector('.settings-panel > header');
  header.firstElementChild.classList.add('sidebar-head','navigation-head');
  nav.classList.add('sidebar-grouped-list');
  const search = navigationSearch(null, () => settingsUi('search_categories'));
  header.append(search.element);
  const empty = el('p', 'settings-search-empty', () => settingsUi('no_categories')); empty.hidden = true; nav.append(empty);
  const groups = [
    ['workbench', [['appearance','settings'],['projects','folder'],['terminal','terminal'],['git','branch'],['copies','copy']]],
    ['capabilities', [['models','chip'],['authorizations','key'],['prompts','file'],['skills','book-open'],['computer-use','monitor-pointer'],['utility','sparkles']]],
    ['integrations', [['mcp','mcp'],['acp','task-handoff'],['web','search'],['remote','remote']]],
    ['application', [['desktop','info']]],
  ];
  function filter() {
    const query = search.input.value.trim().toLocaleLowerCase(); let count = 0;
    for (const group of nav.querySelectorAll('.settings-nav-group')) {
      for (const row of group.querySelectorAll('.settings-nav-item')) {
        const button=row.querySelector('button');
        row.hidden = !button || !button.textContent.toLocaleLowerCase().includes(query);
        if (!row.hidden) count++;
      }
      group.hidden = !group.querySelector('.settings-nav-item:not([hidden])');
    }
    empty.hidden = count > 0;
  }
  function arrange() {
    nav.querySelectorAll(':scope > .settings-group').forEach(node => node.remove());
    for (const [key, items] of groups) {
      let group = nav.querySelector(`[data-settings-group="${key}"]`);
      if (!group) {
        group = sidebarNavigationGroup(() => pageText(key));
        group.classList.add('settings-nav-group');
        group.dataset.settingsGroup = key;
        nav.insertBefore(group, empty);
      }
      for (const [category, icon] of items) {
        const button = nav.querySelector(`[data-settings-category="${category}"]`);
        if (!button) continue;
        button.classList.remove('primary', 'secondary');
        if (button.parentElement.classList.contains('settings-nav-item')) continue;
        button.classList.add('sidebar-nav-row');
        const row = el('div', 'settings-nav-item'); row.append(svgIcon(icon), button); group.append(row);
      }
    }
    filter();
  }
  arrange();
  new MutationObserver(() => {
    if (nav.querySelector(':scope > [data-settings-category]')) arrange();
  }).observe(nav, {childList:true});
  search.input.oninput = filter;
  search.input.onkeydown = event => {
    if (event.key === 'Enter' && !event.isComposing) { event.preventDefault(); nav.querySelector('.settings-nav-item:not([hidden]) button')?.click(); }
  };
  CLATI18n.onChange(() => requestAnimationFrame(filter));
  for (const section of content.querySelectorAll('[data-settings-panel]')) decorateSettingsPanel(section);
  const back = navigationIcon(() => pageText('back_list'),'previous',()=>{ delete page.dataset.detail; refreshViewContext(); });
  back.classList.add('settings-mobile-back'); content.prepend(back);
  const positions = new Map(); let epoch = 0;
  settingsLayout = {
    capture(category) { positions.set(category, content.scrollTop); },
    select(category) { const request=++epoch; page.dataset.detail='true'; requestAnimationFrame(()=>{if(request===epoch)content.scrollTop=positions.get(category)||0;refreshViewContext();}); },
  };
}
