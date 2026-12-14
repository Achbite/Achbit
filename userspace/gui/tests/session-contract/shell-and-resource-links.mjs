import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModule, installGuiFetch } from '../gui-projection-contract.mjs';

test('shell history identifies the command independently of intent and preserves exact fs.read evidence', async t => {
  const { toolActivitySummary } = await loadGuiModule(t, '/src/components/local-agent/ToolActivityDetails.tsx');
  const activity = { kind: 'tool', label: 'bash', status: 'active', tool: { operation: 'bash', resources: [],
    shell: { command: 'rg TODO src', cwd: '.' }, shellIntents: [{ kind: 'search', query: 'TODO', targets: ['src'] }] } };
  assert.equal(toolActivitySummary(activity, 'zh-CN'), 'rg TODO src');
  assert.equal(toolActivitySummary({ ...activity, status: 'completed' }, 'zh-CN'), 'rg TODO src');
  assert.doesNotMatch(toolActivitySummary({ ...activity, status: 'failed' }, 'zh-CN'), /已在|已读取/);
  activity.tool.shell.command = 'cat README.md';
  activity.tool.shellIntents = [{ kind: 'read', targets: ['README.md'] }];
  assert.equal(toolActivitySummary({ ...activity, status: 'completed' }, 'zh-CN'), 'cat README.md');
  assert.match(toolActivitySummary({ ...activity, status: 'completed', tool: { operation: 'fs.read', resources: [{ label: 'README.md' }] } }, 'zh-CN'), /已读取/);
});

test('resource watch preserves non-JSON Host failures and the status of an empty response', async t => {
  const { watchResources } = await loadGuiModule(t, '/src/services/conversationResources.ts');
  const reference = { workspaceId: 'workspace:errors', logicalPath: '' };
  let body = 'upstream unavailable';
  installGuiFetch(t, () => new Response(body, { status: 502 }));
  const watch = () => watchResources('session:errors', [reference], new AbortController().signal, () => {});
  await assert.rejects(watch(), /HTTP 502 upstream unavailable/);
  body = '';
  await assert.rejects(watch(), /HTTP 502/);
});

test('boolean settings reject wrong types and preserve native false', async t => {
  const { useSettingsStore } = await loadGuiModule(t, '/src/state/settingsStore.ts');
  const writes = [];
  installGuiFetch(t, (_url, init) => {
    const { patches } = JSON.parse(init.body);
    writes.push(patches);
    return Response.json({ ok: true, data: { settings: patches, changedKeys: Object.keys(patches), activation: 'immediate' } });
  });
  const store = useSettingsStore.getState(), key = 'gui.usageWidget.enabled';
  await assert.rejects(store.patchUserSetting(key, 'false'), /expected a boolean/);
  await store.patchUserSetting(key, false);
  assert.deepEqual(writes, [{ [key]: false }]);
});

test('generated links round-trip physical file names while authored URLs retain their URI meaning', async t => {
  const { readableResourceLinks, parseLocalTarget } = await loadGuiModule(t, '/src/components/local-agent/resourceLinks.ts');
  const physical = [
    ['/project/2026#2.md', { path: '/project/2026#2.md' }],
    ['/project/draft?again.md:8:3', { path: '/project/draft?again.md', line: 8, column: 3 }],
    ['/project/literal%23.md#L21C2', { path: '/project/literal%23.md', line: 21, column: 2 }],
    [String.raw`C:\Work\Project\2026#2.md:12`, { path: String.raw`C:\Work\Project\2026#2.md`, line: 12, column: 1 }],
  ];
  const text = value => ({ type: 'text', value });
  const elem = (tagName, value, properties = {}) => ({ type: 'element', tagName, properties, children: [text(value)] });
  for (const [raw, expected] of physical) {
    for (const input of [text(raw), elem('code', raw)]) {
      const [anchor] = readableResourceLinks({ type: 'root', children: [input] }).children;
      assert.deepEqual(parseLocalTarget(anchor.properties.href), { ...expected, absolute: true });
      assert.equal(anchor.properties.title, raw);
    }
  }
  const fileUrl = 'file:///project/literal%23.md?mode=read#build';
  for (const input of [text(fileUrl), elem('code', fileUrl), elem('a', 'My heading', { href: fileUrl })]) {
    const [anchor] = readableResourceLinks({ type: 'root', children: [input] }).children;
    assert.deepEqual(parseLocalTarget(anchor.properties.href), { absolute: true, path: '/project/literal#.md', fragment: 'build' });
  }
});
