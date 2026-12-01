/* Markdown 阅读模式交互：默认模式判断、大纲目录追踪、预览查找与阅读状态栏。 */
function isMarkdownFile(path) {
  return /\.(?:md|markdown|mdx)$/i.test(String(path || ''));
}

function defaultMarkdownMode(doc, options = {}) {
  if (!isMarkdownFile(doc?.path)) return 'source';
  if (Number.isSafeInteger(options?.line) && options.line >= 1) return 'source';
  if (!String(doc?.text || '').trim()) return 'source';
  return 'reading';
}

function estimateMarkdownStats(text, headingCount = 0) {
  const plain = String(text || '')
    .replace(/^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/, '')
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`[^`]*`/g, ' ');
  const cjk = (plain.match(/[\u3400-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/g) || []).length;
  const latin = (plain.replace(/[\u3400-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/g, ' ').match(/[A-Za-z0-9_]+/g) || []).length;
  const words = cjk + latin;
  const minutes = words > 0 ? Math.max(1, Math.ceil(words / 240)) : 0;
  return { words, minutes, headings: headingCount };
}

function renderMarkdownReadingFooter(footer, doc, stats) {
  footer.replaceChildren();
  if (!doc) return;
  const info = stats || estimateMarkdownStats(doc.text, 0);
  footer.append(
    el('span', '', () => devText('markdown_words', { count: info.words.toLocaleString(CLATI18n.locale) })),
    ...(info.minutes > 0 ? [el('span', '', () => devText('markdown_read_time', { minutes: info.minutes }))] : []),
    ...(info.headings > 0 ? [el('span', '', () => devText('markdown_headings', { count: info.headings }))] : []),
    el('span', '', doc.bom ? 'UTF-8 BOM' : 'UTF-8'),
  );
  if (doc.readonly) footer.append(el('span', '', () => devText('read_only')));
}

function createMarkdownToc(headings, scrollContainer) {
  const aside = el('aside', 'md-toc');
  CLATI18n.attribute(aside, 'aria-label', () => devText('markdown_outline'));
  const head = el('div', 'md-toc-head');
  head.append(el('strong', '', () => devText('markdown_outline')));
  aside.append(head);
  if (!headings.length) {
    aside.append(el('p', 'md-toc-empty', () => devText('markdown_outline_empty')));
    return { element: aside, destroy() {} };
  }
  const list = el('nav', 'md-toc-list');
  const buttons = new Map();
  const minLevel = Math.min(...headings.map(item => item.level));
  const reducedMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  const setCurrent = activeId => {
    for (const [id, button] of buttons) {
      if (id === activeId) button.setAttribute('aria-current', 'location');
      else button.removeAttribute('aria-current');
    }
  };
  for (const item of headings) {
    const depth = Math.min(3, Math.max(0, item.level - minLevel));
    const button = el('button', 'md-toc-item');
    button.type = 'button';
    button.dataset.depth = String(depth);
    button.textContent = item.text;
    button.title = item.text;
    button.onclick = () => {
      item.element.focus({ preventScroll: true });
      item.element.scrollIntoView({ block: 'start', behavior: reducedMotion ? 'auto' : 'smooth' });
      setCurrent(item.id);
    };
    buttons.set(item.id, button);
    list.append(button);
  }
  aside.append(list);
  setCurrent(headings[0].id);

  // 随阅读区滚动高亮当前可见章节。
  let observer = null;
  if (typeof IntersectionObserver === 'function' && scrollContainer) {
    const visible = new Set();
    observer = new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (entry.isIntersecting) visible.add(entry.target);
        else visible.delete(entry.target);
      }
      const active = headings.find(item => visible.has(item.element));
      if (active) setCurrent(active.id);
    }, { root: scrollContainer, rootMargin: '0px 0px -70% 0px', threshold: 0 });
    for (const item of headings) observer.observe(item.element);
  }
  return { element: aside, destroy() { observer?.disconnect(); } };
}

function collectPreviewTextNodes(root, out = []) {
  for (const child of root?.childNodes || []) {
    if (child.nodeType === 3) {
      if (child.data && child.data.trim()) out.push(child);
    } else if (child.nodeType === 1) {
      if (child.classList?.contains('md-code-head') || child.classList?.contains('md-find-bar')) continue;
      const tag = (child.localName || child.tagName || '').toLowerCase();
      if (tag === 'script' || tag === 'style') continue;
      collectPreviewTextNodes(child, out);
    }
  }
  return out;
}

function createMarkdownFindController(preview, host) {
  const bar = el('div', 'md-find-bar hidden');
  bar.setAttribute('role', 'search');
  CLATI18n.attribute(bar, 'aria-label', () => devText('find'));
  const input = el('input', 'md-find-input');
  input.type = 'search';
  input.autocomplete = 'off';
  CLATI18n.attribute(input, 'placeholder', () => devText('markdown_find_placeholder'));
  CLATI18n.attribute(input, 'aria-label', () => devText('markdown_find_placeholder'));
  const count = el('span', 'md-find-count');
  count.setAttribute('role', 'status');
  const prevBtn = navigationIcon(() => devText('markdown_find_prev'), 'arrow-up', () => step(-1));
  const nextBtn = navigationIcon(() => devText('markdown_find_next'), 'arrow-down', () => step(1));
  const closeBtn = navigationIcon(() => devText('markdown_find_close'), 'close', () => close());
  bar.append(input, count, prevBtn, nextBtn, closeBtn);
  host.prepend(bar);

  let marks = [];
  let index = -1;

  function clearMarks() {
    for (const mark of marks) {
      const parent = mark.parentNode;
      if (!parent) continue;
      parent.replaceChild(document.createTextNode(mark.textContent || ''), mark);
      parent.normalize?.();
    }
    marks = [];
    index = -1;
  }

  function updateStatus() {
    const query = input.value.trim();
    if (!query) {
      count.textContent = '';
    } else if (!marks.length) {
      CLATI18n.bind(count, 'textContent', () => devText('markdown_find_empty'));
    } else {
      const current = index + 1, total = marks.length;
      CLATI18n.bind(count, 'textContent', () => devText('markdown_find_count', { current, total }));
    }
    prevBtn.disabled = !marks.length;
    nextBtn.disabled = !marks.length;
  }

  function highlightCurrent(scroll = true) {
    marks.forEach((mark, i) => mark.classList.toggle('md-find-current', i === index));
    if (scroll && marks[index]) {
      marks[index].scrollIntoView?.({ block: 'center', behavior: 'auto' });
    }
    updateStatus();
  }

  function runSearch(query) {
    clearMarks();
    const needle = String(query || '').trim().toLowerCase();
    if (!needle || !preview) {
      updateStatus();
      return 0;
    }
    const textNodes = collectPreviewTextNodes(preview);

    const maxHits = 500;
    for (const textNode of textNodes) {
      if (marks.length >= maxHits) break;
      const source = textNode.data;
      const lower = source.toLowerCase();
      let cursor = 0, found = lower.indexOf(needle, cursor);
      if (found < 0) continue;
      const fragment = document.createDocumentFragment();
      while (found >= 0 && marks.length < maxHits) {
        if (found > cursor) fragment.append(document.createTextNode(source.slice(cursor, found)));
        const mark = document.createElement('mark');
        mark.className = 'md-find-hit';
        mark.textContent = source.slice(found, found + needle.length);
        marks.push(mark);
        fragment.append(mark);
        cursor = found + needle.length;
        found = lower.indexOf(needle, cursor);
      }
      if (cursor < source.length) fragment.append(document.createTextNode(source.slice(cursor)));
      textNode.parentNode?.replaceChild(fragment, textNode);
    }
    index = marks.length ? 0 : -1;
    highlightCurrent(true);
    return marks.length;
  }

  function step(delta) {
    if (!marks.length) return;
    index = (index + delta + marks.length) % marks.length;
    highlightCurrent(true);
  }

  function open() {
    bar.classList.remove('hidden');
    input.focus();
    input.select?.();
    if (input.value.trim()) runSearch(input.value);
    else updateStatus();
  }

  function close() {
    clearMarks();
    bar.classList.add('hidden');
  }

  input.addEventListener('input', () => runSearch(input.value));
  input.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
    } else if (event.key === 'Enter') {
      event.preventDefault();
      step(event.shiftKey ? -1 : 1);
    }
  });

  return {
    open,
    close,
    search: runSearch,
    step,
    clear: clearMarks,
    isOpen: () => !bar.classList.contains('hidden'),
    destroy() {
      clearMarks();
      bar.remove();
    },
  };
}
