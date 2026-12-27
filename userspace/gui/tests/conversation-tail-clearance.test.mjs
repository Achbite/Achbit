import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

// The conversation body deliberately extends behind the floating composer by
// --conversation-composer-overlap. Anything end-aligned at the tail must keep the
// composer clearance or it parks behind the editor with no scroll left to reach it.
const entry = new URL('../src/components/local-agent/localAgentPanel.css', import.meta.url);
const imports = (await readFile(entry, 'utf8')).trim().split('\n');
const css = (await Promise.all(imports.map(line => {
  const match = /^@import '(.+)';$/.exec(line);
  assert.ok(match, `Expected a local panel stylesheet import, got ${line}`);
  return readFile(new URL(match[1], entry), 'utf8');
}))).join('\n');

function ruleBody(selector) {
  const start = css.indexOf(selector + ' {');
  assert.notEqual(start, -1, `missing rule: ${selector}`);
  const open = css.indexOf('{', start), close = css.indexOf('}', open);
  return css.slice(open + 1, close).replace(/\s+/g, ' ').trim();
}

function declaration(selector, property) {
  const match = ruleBody(selector).match(new RegExp(`(?:^|; )${property}: ([^;]+)`));
  return match?.[1].trim();
}

test('the transcript tail reserves the floating composer clearance', () => {
  assert.equal(declaration('.local-agent:not(.local-agent--empty) .local-agent__transcript',
    'padding-bottom'), 'calc(var(--conversation-tail-gap, 16px) + var(--reading-clearance, 0px))');
  assert.equal(declaration('.local-agent__chat-surface:has(.conversation-change-dock > :is(.conversation-changes--compact, .local-agent__disclosure-slot))',
    '--conversation-tail-gap'), '48px');
  assert.match(ruleBody('.local-agent:not(.local-agent--empty) .local-agent__body'),
    /height: calc\(100% \+ var\(--conversation-composer-overlap, 0px\)\)/);
});

test('an end-aligned failure status keeps its room above the composer', () => {
  const selector = '.local-agent__body[data-following-tail] > .local-agent__transcript:has(> .local-agent__terminal-error)';
  const body = ruleBody(selector);
  assert.match(body, /align-content: safe end/);
  // A bare 16px leaves the failure card and its Continue action inside the region the
  // composer covers, where no reader gesture can reveal it.
  assert.equal(declaration(selector, 'padding-bottom'),
    'calc(16px + var(--reading-clearance, 0px))');
});
