const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function node(tag, className = '') {
  const element = {
    tag,
    className,
    children: [],
    dataset: {},
    classList: {
      add(name) { element.classList.toggle(name, true); },
      toggle(name, on) {
        const names = new Set(element.className.split(/\s+/).filter(Boolean));
        if (on) names.add(name);
        else names.delete(name);
        element.className = [...names].join(' ');
      },
    },
    setAttribute() {},
    append(...kids) {
      for (const kid of kids) element.children.push(kid);
    },
  };
  return element;
}

function specificity(selector) {
  const withoutNot = selector.replace(/:not\([^)]*\)/g, match => {
    const inner = match.slice(5, -1);
    return inner.replace(/\.[\w-]+/g, '.__not__');
  });
  const classes = (withoutNot.match(/\.[\w-]+/g) || []).length;
  const elements = (withoutNot.match(/(^|[\s>+~])[a-zA-Z][\w-]*/g) || []).length;
  return [classes, elements];
}

function beats(left, right) {
  return left[0] > right[0] || (left[0] === right[0] && left[1] > right[1]);
}

test('project file rows use a compact rule that matches the built button', () => {
  const scope = {
    el: (tag, className) => node(tag, className || ''),
    svgIcon: () => node('svg'),
    developmentFileIcon: () => node('svg', 'file-kind-icon'),
    CLATI18n: { attribute() {} },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/development/editor-tree.js', 'utf8').replace(/\r\n/g, '\n'), scope);
  const { row, button } = scope.createProjectTreeRow(
    { path: 'src/lib.rs', name: 'lib.rs', directory: true },
    { selected: () => '', searching: () => false },
  );
  assert.equal(row.className, 'file-tree-row');
  assert.equal(button.tag, 'button');
  assert.ok(button.className.split(/\s+/).includes('review-file'));
  const chevron = button.children.find(child => child.className.split(/\s+/).includes('file-tree-chevron'));
  assert.ok(chevron, 'directory rows expose the chevron the stylesheet rotates');

  const css = fs.readFileSync('web/development/editor.css', 'utf8').replace(/\r\n/g, '\n');
  assert.doesNotMatch(css, /\.editor-tree-item\b/);
  const rule = css.match(/\.dev-editor \.editor-tree \.file-tree-row>button\.review-file\{([^}]+)\}/);
  assert.ok(rule, 'compact density must select the button the tree builds');
  assert.match(rule[1], /padding:4px 6px/);
  assert.match(rule[1], /min-height:28px/);
  assert.match(rule[1], /flex-wrap:nowrap/);
  const compact = specificity('.dev-editor .editor-tree .file-tree-row>button.review-file');
  assert.ok(beats(compact, specificity('.review-file')));
  assert.ok(beats(compact, specificity('.shell-pages button:not(.shell-button):not(.icon-button)')));
});
