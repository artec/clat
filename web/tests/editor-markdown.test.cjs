const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function loadVendorAndMarkdown() {
  const vendorScope = {
    console,
    document: { documentElement: { style: {} }, createElement: () => ({}) },
    navigator: { userAgent: '', vendor: '', platform: '' },
  };
  vendorScope.globalThis = vendorScope;
  vendorScope.self = vendorScope;
  vendorScope.window = vendorScope;
  vm.runInNewContext(fs.readFileSync('web/vendor/dist/entry.js', 'utf8'), vendorScope);

  const scope = {
    console,
    globalThis: { CLATDevelopmentWidgets: vendorScope.CLATDevelopmentWidgets },
    CLATI18n: { locale: 'en', bind() {}, attribute() {} },
    devText: key => key,
    markdownWebAddress: href => (/^https?:\/\//i.test(href) ? href : null),
    Node: { TEXT_NODE: 3 },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/development/editor-markdown-reader.js', 'utf8'), scope);
  vm.runInContext(fs.readFileSync('web/development/editor-markdown.js', 'utf8'), scope);
  return { scope, widgets: vendorScope.CLATDevelopmentWidgets };
}

test('defaultMarkdownMode opens markdown in reading mode unless line-targeted or empty', () => {
  const { scope } = loadVendorAndMarkdown();
  assert.equal(scope.isMarkdownFile('docs/README.md'), true);
  assert.equal(scope.isMarkdownFile('notes.mdx'), true);
  assert.equal(scope.isMarkdownFile('src/main.rs'), false);

  assert.equal(scope.defaultMarkdownMode({ path: 'README.md', text: '# Hello' }), 'reading');
  assert.equal(scope.defaultMarkdownMode({ path: 'README.md', text: '# Hello' }, { line: 12 }), 'source');
  assert.equal(scope.defaultMarkdownMode({ path: 'NEW.md', text: '   \n' }), 'source');
  assert.equal(scope.defaultMarkdownMode({ path: 'src/lib.rs', text: 'fn main() {}' }), 'source');
});

test('parseMarkdownFrontmatter parses metadata safely and preserves plain horizontal rules', () => {
  const { scope } = loadVendorAndMarkdown();
  const sample = '---\ntitle: "Reading Guide"\nauthor: CLAT\ntags:\n  - markdown\n  - ux\n---\n# Heading\nBody';
  const parsed = scope.parseMarkdownFrontmatter(sample);
  assert.equal(parsed.entries.length, 3);
  assert.deepEqual(JSON.parse(JSON.stringify(parsed.entries[0])), { key: 'title', value: 'Reading Guide', list: [] });
  assert.deepEqual(JSON.parse(JSON.stringify(parsed.entries[2])), { key: 'tags', value: '', list: ['markdown', 'ux'] });
  assert.equal(parsed.body, '# Heading\nBody');

  // 非合法 YAML 键值对时整段回退为正文，不误吞水平线。
  const notFrontmatter = '---\nJust a plain sentence without colon\n---\nNext';
  const fallback = scope.parseMarkdownFrontmatter(notFrontmatter);
  assert.equal(fallback.entries.length, 0);
  assert.equal(fallback.body, notFrontmatter);
});

test('highlightCode produces lossless syntax tokens for fenced languages', () => {
  const { widgets } = loadVendorAndMarkdown();
  const rust = 'fn answer() -> usize { 42 }';
  const highlighted = widgets.highlightCode(rust, 'rs');
  assert.equal(highlighted.id, 'rust');
  assert.equal(highlighted.name, 'Rust');
  assert.ok(Array.isArray(highlighted.tokens) && highlighted.tokens.length > 1);
  assert.equal(highlighted.tokens.map(t => t.text).join(''), rust);
  assert.ok(highlighted.tokens.some(t => t.kind === 'keyword' && t.text === 'fn'));
  assert.ok(highlighted.tokens.some(t => t.kind === 'number' && t.text === '42'));

  const unknown = widgets.highlightCode('raw text', 'unknown-lang');
  assert.equal(unknown.tokens, null);
});

test('editorMarkdownPath blocks parent escapes, absolute paths and .git segments', () => {
  const { scope } = loadVendorAndMarkdown();
  assert.equal(scope.editorMarkdownPath('docs/guide.md', './img/a.png'), 'docs/img/a.png');
  assert.equal(scope.editorMarkdownPath('docs/guide.md', '../README.md#intro'), 'README.md');
  assert.equal(scope.editorMarkdownPath('docs/guide.md', '../../etc/passwd'), null);
  assert.equal(scope.editorMarkdownPath('docs/guide.md', '/abs/path.md'), null);
  assert.equal(scope.editorMarkdownPath('docs/guide.md', '../.git/config'), null);
});

test('estimateMarkdownStats counts mixed CJK and Latin words and reading time', () => {
  const { scope } = loadVendorAndMarkdown();
  const stats = scope.estimateMarkdownStats('---\ntitle: t\n---\n你好世界 hello world\n```js\nconst a = 1;\n```', 2);
  assert.equal(stats.words, 6);
  assert.equal(stats.minutes, 1);
  assert.equal(stats.headings, 2);
});

test('collectPreviewTextNodes walks preview text without createTreeWalker and skips code headers', () => {
  const { scope } = loadVendorAndMarkdown();
  const textNode = data => ({ nodeType: 3, data });
  const elem = (tag, classes, childNodes) => ({
    nodeType: 1,
    localName: tag,
    classList: { contains: name => classes.includes(name) },
    childNodes,
  });
  const tree = elem('article', ['editor-markdown-preview'], [
    elem('div', ['md-code-head'], [textNode('Rust'), textNode('Copy')]),
    elem('p', [], [textNode('Remember to validate inputs.')]),
    elem('script', [], [textNode('validate()')]),
  ]);
  const found = scope.collectPreviewTextNodes(tree);
  assert.equal(found.length, 1);
  assert.equal(found[0].data, 'Remember to validate inputs.');
});
