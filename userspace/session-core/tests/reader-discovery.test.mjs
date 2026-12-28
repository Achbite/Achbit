import assert from 'node:assert/strict';
import test from 'node:test';
import { buildAgentProviderRequest } from '../dist/local-agent/contextComposer.js';
import { completedExecutionReply, runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';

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

test('reading scope follows the task for both discovery and active readers', async () => {
  const uri = 'plugin://pdf@first-party';
  for (const input of [
    { text: link, files: [] },
    { text: 'Read pages 2 and 9.' },
    { tools: [tool('pdf.read', uri)], selected: [{ uri, capabilityRefs: ['pdf:paged-text-read'] }] },
  ]) {
    const { content } = await compose(input);
    assert.match(content, /both bounds.*same.*single/i);
    assert.match(content, /whole.*continuation/i);
    assert.match(content, /one locator type/i);
    assert.match(content, /continuation-only fields.*results/i);
    assert.match(content, /content view.*metadata.*director/i);
    assert.match(content, /index.*section.*table.*locator/i);
    assert.match(content, /verify.*text/i);
    assert.match(content, /truncat.*first incomplete.*narrow.*gap/i);
    assert.doesNotMatch(content, /arxiv\.read.*section[=:]|tables\[|tableId/);
    assert.doesNotMatch(content, /startPage|endPage|htmlRevision/);
  }
  const combined = await compose({ text: link });
  assert.equal(combined.content.match(/both bounds/gi)?.length, 1);
  assert.doesNotMatch((await compose({ tools: [] })).content, /both bounds/i);
});

async function followup({ compact, failed, disabled, hidden, missing, intermediate, uri = 'plugin://pdf@first-party',
  question = 'What else did the same page say?' } = {}) {
  const sessionId = 'session:followup', workspaceBindings = [workspaceBinding], events = [];
  let runId = 'run:one';
  const reader = tool('pdf.read', uri);
  const add = (type, payload, callId) => {
    const sequence = events.length + 1;
    events.push({ sessionId, runId, sequence, eventId: 'event:' + sequence, type, payload, callId });
  };
  const start = (content, tools) => {
    const runtime = runtimeSnapshot(runId, { tools });
    runtime.selectedPlugins.plugins = tools.includes(reader) ? [{ uri, capabilityRefs: ['pdf:paged-text-read'] }] : [];
    for (const alias of runtime.providerToolAliases) if (alias.canonicalName === search.name) alias.wireName = 'find_plugins';
    const inputMessageId = 'message:' + runId;
    add('message.committed', { role: 'user', content, messageId: inputMessageId });
    add('run.started', { inputMessageId, runtimeSnapshot: runtime, workspaceBindings });
    return runtime;
  };
  const send = async runtime => {
    const result = await buildAgentProviderRequest({ sessionId, runId, runtime, events, workspaceBindings,
      providerRequestId: 'request:' + events.length, responseConstraint: 'normal' });
    add('context.composed', result.receipt);
    return result.request;
  };
  const first = start('Read report.pdf', [reader]), issued = await send(first);
  const input = { path: 'report.pdf' }, callId = 'call:read', providerCallId = 'native:read', attemptId = 'attempt:read';
  add('tool.requested', { toolName: reader.name, providerCallId, input, attemptId }, callId);
  add('provider.turn.settled', { providerRequestId: issued.requestId, providerRuntimeRef: first.provider.providerRuntimeRef,
    purpose: 'agent', outcome: 'completed', orderedCallIds: [callId] });
  const { record } = completedExecutionReply({ ...first, sessionId, runId, callId, toolName: reader.name, attemptId,
    toolBindingRef: reader.toolBindingRef, input }, { text: 'untrusted fragment', truncatedOutput: true });
  record.preparedEffect.origin = 'extension';
  if (failed) Object.assign(record, { outcome: 'failed', error: { code: 'reader_error', message: 'Failed' } });
  add('tool.completed', { record }, callId);
  const last = await send(first);
  add('provider.turn.settled', { providerRequestId: last.requestId, providerRuntimeRef: first.provider.providerRuntimeRef,
    purpose: 'agent', outcome: 'completed', orderedCallIds: [] });
  add('message.committed', { role: 'assistant', messageId: 'message:answer', content: 'A.', providerRequestId: last.requestId });
  if (intermediate) {
    runId = 'run:repeat';
    const repeat = start('Repeat that answer without rereading.', [reader, search]);
    let reply = await send(repeat);
    if (intermediate === 'search') {
      const input = { query: 'ledger' }, callId = 'call:other', attemptId = 'attempt:other';
      add('tool.requested', { toolName: search.name, providerCallId: 'native:other', input, attemptId }, callId);
      add('provider.turn.settled', { providerRequestId: reply.requestId, providerRuntimeRef: repeat.provider.providerRuntimeRef,
        purpose: 'agent', outcome: 'completed', orderedCallIds: [callId] });
      const { record } = completedExecutionReply({ ...repeat, sessionId, runId, callId, toolName: search.name, attemptId,
        toolBindingRef: search.toolBindingRef, input }, { plugins: [], total: 0 });
      add('tool.completed', { record }, callId);
      reply = await send(repeat);
    }
    add('provider.turn.settled', { providerRequestId: reply.requestId, providerRuntimeRef: repeat.provider.providerRuntimeRef,
      purpose: 'agent', outcome: 'completed', orderedCallIds: [] });
    add('message.committed', { role: 'assistant', messageId: 'message:repeat', content: 'A.', providerRequestId: reply.requestId });
  }
  if (compact) add('context.compacted', { compactionId: 'compact', coveredThroughSequence: events.length, summary: 'Summary' });
  runId = 'run:two';
  const runtime = start(question, disabled ? [] : missing ? [search, install] : [reader, search]);
  if (hidden) events.at(-1).payload.contextStart = { historyThroughSequence: events.length - 2 };
  const result = await send(runtime);
  assert.deepEqual((await send(runtime)).messages, result.messages);
  return result.messages.findLast(m => m.role === 'user').content;
}

test('follow-ups use only visible reader evidence and preserve provenance and freshness boundaries', async () => {
  for (const question of ['What else did the same page say?', 'Read the next page.', 'The file changed. Recheck it.']) {
    const content = await followup({ question });
    assert.ok(content.startsWith(question));
    assert.match(content, /visible.*same source.*version/i);
    assert.match(content, /missing.*fresh.*changed/i);
    assert.doesNotMatch(content, /untrusted fragment|report\.pdf|call:read/);
  }
  for (const options of [{ failed: true }, { compact: true }, { hidden: true }, { disabled: true },
    { uri: 'plugin://impostor@local' }]) {
    assert.equal(await followup(options), 'What else did the same page say?');
  }
});

test('a missing prior reader routes fresh evidence through current discovery even after a text-only turn', async () => {
  const question = 'Reopen page four of the same file.';
  for (const intermediate of [false, true]) {
    const content = await followup({ question, missing: true, intermediate });
    assert.match(content, /only if.*earlier.*source/i);
    assert.match(content, /find_plugins.*query "pdf"/);
    assert.match(content, /do not.*shell/i);
    assert.doesNotMatch(content, /untrusted fragment|report\.pdf|pdf[._]read|plugin:\/\/|plugin_install/);
  }
  for (const options of [{ failed: true }, { compact: true }, { hidden: true }, { uri: 'plugin://impostor@local' },
    { question: 'Read https://example.org/another' }, { intermediate: 'search' }, { missing: false }]) {
    assert.doesNotMatch(await followup({ question, missing: true, intermediate: true, ...options }), /find_plugins|shell/);
  }
});

test('a named plugin request keeps its discovery binding without altering the user message', async () => {
  for (const text of ['Use the Ledger plugin to inspect balances.', '请用账本插件核实余额。', 'Use the Ledger Reader plugin.']) {
    const { content, receipt } = await compose({ text, files: [] });
    assert.equal(receipt.tools.filter(t => t.canonicalName === 'plugin.search' && t.wireName === 'find_plugins').length, 1);
    assert.equal(content, text);
    assert.equal(content.split(text).length, 2);
    assert.doesNotMatch(content, /both bounds|approval card|registrationId/);
    for (const extra of [{ controls: [] }, { tools: [] }, { policy: { allowExternalTools: false } }]) {
      assert.doesNotMatch((await compose({ text, files: [], ...extra })).content, /find_plugins/);
    }
  }
  assert.doesNotMatch((await compose({ text: 'Check the balance.', files: [] })).content, /find_plugins/);
});

test('an already selected alternative receives scope guidance without a redundant lookup', async () => {
  const uri = 'plugin://other@local';
  const { content } = await compose({ tools: [search, tool('other.extract', uri)],
    selected: [{ uri, capabilityRefs: ['pdf:paged-text-read'] }] });
  assert.match(content, /both bounds/i);
  assert.doesNotMatch(content, /find_plugins|approval card|pdf_read/);
});

test('general discussion and development of plugins preserve the original user message', async () => {
  for (const text of ['Develop and use a plugin in this task.', 'What is a plugin?', 'How do plugins work?',
    '介绍一下插件机制。', '请帮我开发一个插件。', '这个插件如何实现？', '用户如何安装插件？',
    '这个应用的插件怎么做？', '请帮我开发并使用一个插件。', '不要用账本插件。', 'Do not use the Ledger plugin.']) {
    assert.equal((await compose({ text, files: [] })).content, text);
  }
});

test('explicit filenames keep the same-source requirement and do not override a recheck', async () => {
  for (const question of ['What else is on that page of report.pdf?', 'Read another.pdf instead.',
    'I replaced report.pdf. Recheck page 1.']) {
    const content = await followup({ question });
    assert.ok(content.startsWith(question));
    assert.match(content, /visible.*same source.*version/i);
    assert.match(content, /fresh.*changed/i);
    assert.doesNotMatch(content, /untrusted fragment|call:read/);
  }
});

test('content shortcuts leave explicit metadata and directory requests intact', async () => {
  for (const text of ['Only report the metadata for https://arxiv.org/abs/2401.04088v1',
    'List the root directory at https://github.com/owner/project']) {
    const { content } = await compose({ text, files: [] });
    assert.match(content, /honor.*metadata.*directory requests/i);
    assert.match(content, /for content questions.*content view/i);
  }
});
