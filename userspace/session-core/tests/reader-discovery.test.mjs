import assert from 'node:assert/strict';
import test from 'node:test';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';

const attachment = { referenceId: 'file:report', kind: 'file', workspaceId: workspaceBinding.workspaceId,
  logicalPath: 'article.pdf', mediaType: 'application/pdf', displayName: 'article.pdf', byteLength: 123 };
const link = 'Read https://arxiv.org/abs/2401.04088v1 and check the numbers.';
const tool = (name, pluginUri) => ({ name, toolBindingRef: 'binding:' + name, description: name,
  origin: pluginUri ? 'extension' : 'coreBuiltin', ...(pluginUri ? { pluginUri } : {}), availability: 'callable',
  possibleEffects: ['localRead'], inputSchema: { type: 'object', properties: {} } });
const search = tool('plugin.search'), install = tool('plugin.install');

async function compose({ text = 'Read this attachment.', files = [attachment], tools = [search, install],
  controls, nativeFiles, policy, history = [], selected = [] } = {}) {
  const sessionId = 'session:reading', runId = 'run:read', workspaceBindings = [workspaceBinding];
  const runtime = runtimeSnapshot(runId, { tools });
  for (const alias of runtime.providerToolAliases) if (alias.canonicalName === search.name) alias.wireName = 'find_plugins';
  if (controls) runtime.toolSelection = { controls };
  if (policy) runtime.environment.agentComposition = { policyConstraints: policy };
  if (nativeFiles) runtime.provider.fileInputMediaTypes = nativeFiles;
  runtime.selectedPlugins.plugins = selected;
  const events = [
    { type: 'message.committed', sessionId, sequence: 1, eventId: 'e:input',
      payload: { role: 'user', messageId: 'm:read', content: text, filesystemReferences: files } },
    { type: 'run.started', runId, sessionId, sequence: 2, eventId: 'e:run',
      payload: { inputMessageId: 'm:read', workspaceBindings, runtimeSnapshot: runtime } },
    ...history,
  ];
  const { request, receipt } = await buildAgentProviderRequest({ sessionId, runId, runtime, events, workspaceBindings,
    providerRequestId: 'request:' + history.length, responseConstraint: 'normal' });
  return { receipt, content: request.messages.find(message => message.role === 'user').content };
}

test('the first user input names a canonical reader query from its actual callable tool view', async () => {
  const { content, receipt } = await compose();
  assert.match(content, /find_plugins.*"pdf"/);
  assert.match(content, /approval card/);
  assert.match(content, /without searching again/i);
  assert.doesNotMatch(content, /native:|plugin_install|plugin_enable|pdf_read/);
  const paper = await compose({ text: link, files: [] });
  assert.match(paper.content, /find_plugins.*"arxiv.read"/);
  const uri = 'plugin://pdf@first-party';
  const active = { tools: [search, tool('pdf.read', uri)], selected: [{ uri, capabilityRefs: ['pdf:paged-text-read'] }] };
  assert.match((await compose(active)).content, /pdf_read/);
  assert.doesNotMatch((await compose(active)).content, /find_plugins|approval card/);
  const replay = await compose({ ...active, history: [
    { type: 'context.composed', sequence: 3, sessionId: 'session:reading', runId: 'run:read', eventId: 'e:receipt', payload: receipt },
  ] });
  assert.equal(replay.content, content);
});

test('reader guidance respects native input, scoped tools, trusted origins and declared alternatives', async () => {
  for (const input of [
    { nativeFiles: ['application/pdf'] }, { tools: [] }, { controls: [] },
    { policy: { allowExternalTools: false } }, { text: link, files: [], policy: { allowHostExecution: false } },
    { text: 'Read https://arxiv.org.bad.example/abs/2401.04088v1', files: [] },
    { text: 'Read https://name@arxiv.org/abs/2401.04088v1', files: [] },
    { text: 'Read article.pdf', files: [{ ...attachment, mediaType: 'text/plain' }] },
  ]) assert.doesNotMatch((await compose(input)).content, /find_plugins|approval card/);
  const lookup = await compose({ tools: [search] });
  assert.match(lookup.content, /find_plugins/);
  assert.doesNotMatch(lookup.content, /approval card/);
  const uri = 'plugin://other@local';
  const alternate = await compose({ tools: [search, install, tool('other.extract', uri)],
    selected: [{ uri, capabilityRefs: ['pdf:paged-text-read'] }] });
  assert.doesNotMatch(alternate.content, /find_plugins|approval card/);
});

test('GitHub discovery uses the declared reader and rejects unrelated links or disabled host tools', async () => {
  const url = 'https://github.com/owner/project/pull/24/files';
  const request = { text: 'Review ' + url, files: [] };
  assert.match((await compose(request)).content, /find_plugins.*"github.read"/);
  for (const text of [url.replace('.com', '.com.example'), url.replace('github', 'name@github'),
    url.replace('https', 'http'), url.replace('pull/24/files', 'settings')]) {
    assert.doesNotMatch((await compose({ text, files: [] })).content, /find_plugins|approval card/);
  }
  assert.doesNotMatch((await compose({ ...request, policy: { allowExternalTools: false } })).content, /find_plugins|approval card/);
});

test('a local filename can suggest discovery for reading without selecting or attaching a file', async () => {
  for (const text of ['请检查 article.pdf 第 5 页。', 'Read `reports/Report.PDF`.', 'Read "a report.pdf".', '核对（资料.pdf）第 3 页。',
    '核对“article.pdf”第5页', '请核对article.pdf第5页', '核对《附件.PDF》里的数据']) {
    const request = { text, files: [] };
    const { content, receipt } = await compose(request);
    assert.match(content, /reading.*find_plugins.*"pdf"/i);
    assert.match(content, /existing file/i);
    assert.match(content, /output.*skip.*reader/i);
    assert.doesNotMatch(content, /attached resources|native:achbit|pdf_read/);
    assert.equal(receipt.tools.some(t => t.origin === 'extension'), false);
    assert.doesNotMatch((await compose({ ...request, controls: [] })).content, /find_plugins/);
    assert.doesNotMatch((await compose({ ...request, policy: { allowHostExecution: false } })).content, /find_plugins/);
  }
  for (const text of ['Read https://example.org/a.pdf', 'See //host/a.pdf', 'Read notes.pdf.zip', 'Review a.pdf-old',
    'Read https://arxiv.org.bad.example/paper.pdf', 'check .pdf', 'Check a.pdf/src', 'Read file:///tmp/file.pdf']) {
    assert.doesNotMatch((await compose({ text, files: [] })).content, /find_plugins/);
  }
});
