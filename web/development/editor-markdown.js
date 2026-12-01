const editorMarkdownTags = new Set(`
  a b blockquote br caption center code col colgroup dd del details div dl dt em
  figcaption figure h1 h2 h3 h4 h5 h6 hr i img input kbd li mark ol p pre s samp
  span strong sub summary sup table tbody td tfoot th thead tr ul
`.trim().split(/\s+/));

const editorMarkdownAlertKinds = {
  note: { key: 'alert_note', icon: 'info' },
  tip: { key: 'alert_tip', icon: 'plan' },
  important: { key: 'alert_important', icon: 'sparkles' },
  warning: { key: 'alert_warning', icon: 'help' },
  caution: { key: 'alert_caution', icon: 'close' },
};

function parseMarkdownFrontmatter(text) {
  const source = String(text || '');
  const match = /^---[ \t]*\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(source);
  if (!match) return { entries: [], body: source };
  const lines = match[1].replace(/\r\n?/g, '\n').split('\n');
  const entries = [];
  let current = null;
  for (const raw of lines) {
    const trimmed = raw.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const listItem = /^\s*-\s+(.+)$/.exec(raw);
    if (listItem && current) {
      const value = stripYamlQuotes(listItem[1].trim());
      if (value) current.list.push(value);
      continue;
    }
    const kv = /^([A-Za-z0-9_.-]+)\s*:\s*(.*)$/.exec(trimmed);
    if (!kv) {
      // 存在非预期结构时整体回退，不误吞正文水平线。
      return { entries: [], body: source };
    }
    const key = kv[1];
    const rest = kv[2].trim();
    if (rest.startsWith('[') && rest.endsWith(']')) {
      const list = rest.slice(1, -1).split(',').map(v => stripYamlQuotes(v.trim())).filter(Boolean);
      current = { key, value: '', list };
    } else {
      current = { key, value: stripYamlQuotes(rest), list: [] };
    }
    entries.push(current);
  }
  if (!entries.length) return { entries: [], body: source };
  return { entries, body: source.slice(match[0].length) };
}

function stripYamlQuotes(value) {
  if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) {
    return value.slice(1, -1);
  }
  return value;
}

function renderMarkdownFrontmatter(entries) {
  if (!entries.length) return null;
  const details = el('details', 'md-frontmatter');
  details.open = entries.length <= 4;
  const summary = el('summary', 'md-frontmatter-summary');
  summary.append(el('span', '', () => devText('markdown_frontmatter')), el('small', '', String(entries.length)));
  const grid = el('dl', 'md-frontmatter-grid');
  for (const item of entries) {
    const row = el('div', 'md-frontmatter-row');
    row.append(el('dt', '', item.key));
    const dd = el('dd');
    if (item.list.length) {
      const tags = el('div', 'md-frontmatter-tags');
      for (const tag of item.list) tags.append(el('span', 'md-frontmatter-tag', tag));
      dd.append(tags);
    } else {
      dd.textContent = item.value || '—';
    }
    row.append(dd);
    grid.append(row);
  }
  details.append(summary, grid);
  return details;
}

function editorMarkdownPath(documentPath, reference) {
  const decoded = decodeEditorMarkdownReference(reference.split(/[?#]/, 1)[0]);
  if (!decoded || decoded.startsWith('/') || /[\\:\x00-\x1f\x7f]/.test(decoded)) return null;
  const parts = documentPath.split('/').slice(0, -1);
  for (const part of decoded.split('/')) {
    if (!part || part === '.') continue;
    if (part.toLowerCase() === '.git') return null;
    if (part === '..') {
      if (!parts.length) return null;
      parts.pop();
    } else {
      parts.push(part);
    }
  }
  return parts.join('/') || null;
}

function decodeEditorMarkdownReference(value) {
  try { return decodeURIComponent(value); }
  catch (_) { return null; }
}

function editorMarkdownLink(link, reference, context) {
  const external = markdownWebAddress(reference);
  const fragment = reference.startsWith('#');
  const path = external || fragment ? null : editorMarkdownPath(context.path, reference);
  if (!external && !fragment && !path) return;
  link.href = external || (fragment ? reference : '#');
  if (external) {
    link.target = '_blank';
    link.rel = 'noopener noreferrer';
  }
  link.addEventListener('click', event => {
    event.preventDefault();
    if (external) {
      void openMarkdownUrl(external).catch(context.reportError);
    } else if (path) {
      void context.openFile(path);
    } else {
      const target = context.anchors.get(decodeEditorMarkdownReference(reference.slice(1)));
      target?.focus({preventScroll:true});
      target?.scrollIntoView({block:'start'});
    }
  });
}

function editorMarkdownAttributes(source, node) {
  const tag = node.localName;
  const alignment = source.getAttribute('align')?.toLowerCase();
  if (['left', 'center', 'right', 'justify'].includes(alignment)) node.style.textAlign = alignment;
  if (['td', 'th'].includes(tag)) {
    for (const attr of ['colspan', 'rowspan']) {
      const value = source.getAttribute(attr);
      if (/^[1-9]\d{0,2}$/.test(value)) node.setAttribute(attr, value);
    }
  }
  if (tag === 'col') {
    const width = source.getAttribute('width') || /^\s*width\s*:\s*(\d+(?:\.\d+)?%)\s*;?\s*$/i.exec(source.getAttribute('style'))?.[1];
    if (/^(?:100|[1-9]?\d(?:\.\d+)?)%$/.test(width)) node.style.width = width;
  }
  if (tag === 'details') node.open = source.hasAttribute('open');
  if (tag === 'ol' && /^-?\d{1,9}$/.test(source.getAttribute('start'))) node.start = Number(source.getAttribute('start'));
  const title = source.getAttribute('title');
  if (title) node.title = title;
}

function editorMarkdownAnchor(source, node, context) {
  const explicit = source.id || (node.localName === 'a' && source.getAttribute('name'));
  const heading = /^h[1-6]$/.test(node.localName);
  if (!explicit && !heading) return;
  node.tabIndex = -1;
  if (explicit && !context.anchors.has(explicit)) context.anchors.set(explicit, node);
  if (!heading) return;
  const headingText = node.textContent.trim();
  const base = headingText.toLowerCase().replace(/[^\p{L}\p{M}\p{N}_\- ]/gu, '').replace(/ /g, '-');
  let slug = base || ('heading-' + (context.headings.length + 1));
  if (slug !== explicit) {
    const prefix = slug;
    for (let suffix = 1; context.anchors.has(slug); suffix++) slug = prefix + '-' + suffix;
    context.anchors.set(slug, node);
  }
  const level = Number(node.localName[1]);
  if (headingText && level <= 4) {
    context.headings.push({ level, text: headingText, id: slug, element: node });
  }
}

function editorMarkdownImage(source, context) {
  const fallback = el('span', 'editor-preview-image-alt', source.alt);
  const path = editorMarkdownPath(context.path, source.getAttribute('src') || '');
  if (path) context.images.push({source, fallback, path});
  return fallback;
}

function editorMarkdownAlert(source, context) {
  const children = [...source.childNodes].filter(child =>
    child.nodeType !== Node.TEXT_NODE || child.data.trim() !== '');
  const first = children[0];
  if (!first || first.localName !== 'p') return null;
  const firstChild = first.firstChild;
  if (!firstChild || firstChild.nodeType !== Node.TEXT_NODE) return null;
  const marker = /^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?:[ \t]*\r?\n|[ \t]*$)/i.exec(firstChild.data);
  if (!marker) return null;
  const kind = marker[1].toLowerCase();
  const meta = editorMarkdownAlertKinds[kind];
  if (!meta) return null;

  const box = el('div', 'md-alert');
  box.dataset.alert = kind;
  const title = el('div', 'md-alert-title');
  title.append(svgIcon(meta.icon), el('span', '', () => devText(meta.key)));
  box.append(title);

  // 复制首段中去掉 [!KIND] 标记后的剩余内容。
  const firstParagraph = document.createElement('p');
  const remainder = firstChild.data.slice(marker[0].length);
  if (remainder) firstParagraph.append(document.createTextNode(remainder));
  let skipLeadingBr = !remainder;
  for (let i = 1; i < first.childNodes.length; i++) {
    const child = first.childNodes[i];
    if (skipLeadingBr && child.localName === 'br') {
      skipLeadingBr = false;
      continue;
    }
    skipLeadingBr = false;
    const safe = copyEditorMarkdown(child, context);
    if (safe) firstParagraph.append(safe);
  }
  if (firstParagraph.childNodes.length) box.append(firstParagraph);

  for (let i = 1; i < children.length; i++) {
    const safe = copyEditorMarkdown(children[i], context);
    if (safe) box.append(safe);
  }
  return box;
}

function editorMarkdownCodeBlock(source) {
  const codeSource = [...source.childNodes].find(child => child.localName === 'code');
  if (!codeSource) return null;
  const rawClass = codeSource.getAttribute('class') || '';
  const langMatch = /(?:^|\s)language-([A-Za-z0-9_+#.-]+)/i.exec(rawClass);
  const rawLang = langMatch ? langMatch[1] : '';
  const rawCode = codeSource.textContent || '';
  const highlighted = typeof globalThis.CLATDevelopmentWidgets?.highlightCode === 'function'
    ? globalThis.CLATDevelopmentWidgets.highlightCode(rawCode, rawLang)
    : null;

  const wrap = el('div', 'md-code-block');
  const head = el('div', 'md-code-head');
  const label = highlighted?.name || rawLang || '';
  head.append(el('span', 'md-code-lang', label));

  const copyBtn = el('button', 'md-code-copy');
  copyBtn.type = 'button';
  const copyText = el('span', '', () => devText('markdown_copy_code'));
  copyBtn.append(svgIcon('copy'), copyText);
  let resetTimer = null;
  copyBtn.onclick = () => {
    void navigator.clipboard?.writeText(rawCode).then(() => {
      copyBtn.dataset.copied = 'true';
      CLATI18n.bind(copyText, 'textContent', () => devText('markdown_copied'));
      clearTimeout(resetTimer);
      resetTimer = setTimeout(() => {
        delete copyBtn.dataset.copied;
        CLATI18n.bind(copyText, 'textContent', () => devText('markdown_copy_code'));
      }, 1600);
    }).catch(() => {});
  };
  head.append(copyBtn);

  const pre = document.createElement('pre');
  const code = document.createElement('code');
  if (highlighted?.tokens?.length) {
    for (const token of highlighted.tokens) {
      if (!token.kind) {
        code.append(document.createTextNode(token.text));
      } else {
        const span = document.createElement('span');
        span.className = 'dev-tok-' + token.kind;
        span.textContent = token.text;
        code.append(span);
      }
    }
  } else {
    code.textContent = rawCode;
  }
  pre.append(code);
  wrap.append(head, pre);
  return wrap;
}

function copyEditorMarkdown(source, context) {
  if (source.nodeType === Node.TEXT_NODE) return document.createTextNode(source.data);
  if (source.namespaceURI !== 'http://www.w3.org/1999/xhtml' || !editorMarkdownTags.has(source.localName)) return null;
  const tag = source.localName;
  if (tag === 'img') return editorMarkdownImage(source, context);
  if (tag === 'input' && source.type !== 'checkbox') return null;
  if (tag === 'blockquote') {
    const alert = editorMarkdownAlert(source, context);
    if (alert) return alert;
  }
  if (tag === 'pre') {
    const codeBlock = editorMarkdownCodeBlock(source);
    if (codeBlock) return codeBlock;
  }
  const node = document.createElement(tag);
  editorMarkdownAttributes(source, node);
  if (tag === 'input') {
    node.type = 'checkbox';
    node.disabled = true;
    node.checked = source.hasAttribute('checked');
  }
  for (const child of source.childNodes) {
    const safe = copyEditorMarkdown(child, context);
    if (safe) node.append(safe);
  }
  if (tag === 'a') editorMarkdownLink(node, source.getAttribute('href')?.trim() || '', context);
  editorMarkdownAnchor(source, node, context);
  if (tag !== 'table') return node;
  const scroller = el('div', 'table-scroll');
  scroller.append(node);
  return scroller;
}

async function loadEditorMarkdownImages(images, signal) {
  for (const {source, fallback, path} of images) {
    if (signal.aborted) break;
    try {
      const {base64, media_type} = await rpc('editor.previewImage', {path}, {signal});
      if (signal.aborted) break;
      const bytes = Uint8Array.from(atob(base64), char => char.charCodeAt(0));
      const image = new Image();
      image.alt = source.alt;
      if (source.title) image.title = source.title;
      for (const attr of ['width', 'height']) {
        const value = source.getAttribute(attr);
        if (/^[1-9]\d{0,3}$/.test(value)) image.setAttribute(attr, value);
      }
      // Decode as an image and revoke before exposing the element. The SVG
      // bytes are available only to the browser's inert image renderer.
      const url = URL.createObjectURL(new Blob([bytes], {type:media_type}));
      try {
        image.src = url;
        await image.decode();
      } finally {
        URL.revokeObjectURL(url);
      }
      if (!signal.aborted) fallback.replaceWith(image);
    } catch (_) {
      // Keep the image's alternative text when the project asset is unavailable.
    }
  }
}

function renderEditorMarkdown(preview, doc, {openFile, reportError, onRendered} = {}) {
  // Template content is inert. Only freshly created, explicitly allowed
  // nodes enter the live document, so the source can't trigger navigation,
  // requests, scripts or style changes as a side effect of parsing.
  const template = document.createElement('template');
  const context = {path:doc.path, openFile, reportError, anchors:new Map(), headings:[], images:[]};
  const controller = new AbortController();
  try {
    const {entries, body} = parseMarkdownFrontmatter(doc.text);
    const fragment = document.createDocumentFragment();
    const frontmatter = renderMarkdownFrontmatter(entries);
    if (frontmatter) fragment.append(frontmatter);
    template.innerHTML = globalThis.CLATDevelopmentWidgets.parseMarkdown(body);
    for (const child of template.content.childNodes) {
      const safe = copyEditorMarkdown(child, context);
      if (safe) fragment.append(safe);
    }
    preview.append(fragment);
    void loadEditorMarkdownImages(context.images, controller.signal);
    const stats = typeof estimateMarkdownStats === 'function'
      ? estimateMarkdownStats(doc.text, context.headings.length)
      : null;
    onRendered?.({ headings: context.headings, anchors: context.anchors, stats });
  } catch (_) {
    preview.append(el('pre', '', doc.text));
    onRendered?.({ headings: [], anchors: context.anchors, stats: null });
  }
  return () => controller.abort();
}
