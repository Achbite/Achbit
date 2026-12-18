import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test from 'node:test';
import { loadGuiModule } from './gui-projection-contract.mjs';

const read = path => readFile(new URL(path, import.meta.url), 'utf8');
const pack = async language => JSON.parse(await read('../../../config/i18n/' + language + '.json'));

function placeholders(value) {
  if (typeof value === 'string') return (value.match(/\{[\w.-]+\}/gu) ?? []).sort();
  return Object.fromEntries(Object.entries(value).map(([key, text]) => [key, placeholders(text)]));
}

test('locale catalogs have the same keys and placeholders, including settings options', async () => {
  const [en, zh] = await Promise.all([pack('en-US'), pack('zh-CN')]);
  for (const group of ['messages', 'settings']) {
    assert.deepEqual(placeholders(en[group]), placeholders(zh[group]), group);
  }
});

test('the startup screen uses the same wording before and after the GUI loads', async () => {
  const html = await read('../achbit-gui.html');
  const boot = JSON.parse(html.match(/const BOOT_I18N = (\{[\s\S]*?\});/u)[1]);
  for (const lang of ['en-US', 'zh-CN']) {
    const { messages } = await pack(lang);
    for (const key of ['achbitGui.boot.startingTitle', 'achbitGui.boot.loadingWorkbench']) {
      assert.ok(boot[lang][key]);
      assert.equal(boot[lang][key], messages[key]);
    }
  }
});

test('service errors use their code and leave supplied detail intact', async t => {
  const { localizedError } = await loadGuiModule(t, '/src/i18n.ts');
  const raw = 'timeout: {counter}';
  assert.equal(localizedError('zh-CN', raw, 'mcp_server_timeout'), 'MCP 服务响应超时。');
  assert.equal(localizedError('en-US', raw, 'mcp_server_timeout'), 'The MCP server timed out.');
  assert.equal(localizedError('zh-CN', 'provider_usage_invalid: {counter}'), '模型用量无效。 {counter}');
  assert.equal(localizedError('zh-CN', raw, 'unknown_service'), raw);
});
