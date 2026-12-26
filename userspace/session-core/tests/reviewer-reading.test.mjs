import test from 'node:test';
import { emptySessionState } from '../dist/index.js';
import {
  workspaceBinding, runtimeSnapshot, createSession, actorWith, providerEvent, emptyKernel,
  completedExecutionReply, failedExecutionReply, messageCommand, waitForProjection, readEvents,
} from './local-agent-fixtures.mjs';
import { prepareApprovalReview } from '../dist/local-agent/approvalReview.js';
import { reviewOutputBlock } from '../dist/local-agent/provider/output.js';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { reviewerPreparation, shell, shellReply, context } from './support/reviewerFixture.mjs';



const reviewHistoryTool = { toolBindingRef: 'binding:session-read', name: 'session.read', origin: 'coreBuiltin',
  availability: 'callable', description: 'Read session history', possibleEffects: ['localRead'],
  inputSchema: { type: 'object', properties: { sessionId: { type: 'string' }, view: { type: 'string' } }, required: ['sessionId'] } };
const reviewFileTool = { toolBindingRef: 'binding:fs-read', name: 'fs.read', origin: 'coreBuiltin',
  availability: 'callable', description: 'Read file', possibleEffects: ['workspaceRead'],
  inputSchema: { type: 'object', properties: { path: { type: 'string' } }, required: ['path'] } };

test('the review history default applies only when the view is absent', () => {
  const request = { purpose: 'approvalReview', sessionId: 'session:review' };
  const call = { kind: 'toolCall', name: 'session.read', input: { sessionId: request.sessionId } };
  assert.equal(reviewOutputBlock(call, request), call);
  for (const view of [null, ['messages']]) {
    const result = reviewOutputBlock({ ...call, input: { ...call.input, view } }, request);
    assert.equal(result.kind, 'toolCallRejected');
    assert.equal(result.error.code, 'approval_review_read_scope');
  }
});

test('review file addresses survive truncated input excerpts without publishing or guessing an unavailable root', () => {
  const sessionId = 'session:review-clipping', runId = 'run:review-clipping', callId = 'call:scope';
  const second = { workspaceId: 'private:second-id', displayName: 'Notes' }, retired = 'private:retired-id';
  const path = 'notes/check.sh', literal = '  {"workspaceId":"business-data"}\n', source = literal + 'x'.repeat(6200);
  const record = (workspaceId, recordId) => ({ recordId, toolName: 'fs.write', outcome: 'completed', input: { path, content: source, workspaceId },
    preparedEffect: { workspaceId, canonicalInvocation: { arguments: { path } } }, output: { saved: true, fileChanges: [{ workspaceId, path }] } });
  const records = [record(second.workspaceId, 'record:known'), record(retired, 'record:unavailable')];
  const events = [...records.map((record, i) => ({ type: 'tool.completed', sequence: i + 1, sessionId, runId, payload: { record } })),
    { type: 'tool.requested', sequence: 3, sessionId, runId, callId, payload: { toolName: 'bash', input: { workspaceId: retired, command: 'sh notes/check.sh' } } }];
  const snapshot = { events, state: { ...emptySessionState(sessionId), run: { runId, workspaceBindings: [workspaceBinding, second] } } };
  const approval = { runId, callId, preview: { effects: ['process'], logicalTargets: ['.'], operation: { toolName: 'bash', arguments: { command: 'sh notes/check.sh' } },
    authorizationContext: { fileEnvironment: { workspaceId: retired }, networkEnvironment: { workspaceId: retired } } } };
  const request = prepareApprovalReview(snapshot, runtimeSnapshot(runId, { contextWindowTokens: 16384 }), approval, 'request:review-clipping').request;
  const packet = JSON.parse(request.messages[1].content);
  const [known, unavailable] = packet.recentObservations.records;
  assert.deepEqual(known.file, { workspace: 'workspace2', path });
  assert.equal(known.input.truncated, true);
  assert.ok(known.input.text.includes(JSON.stringify(literal).slice(1, -1)), 'file contents that look like selectors remain untouched');
  assert.deepEqual(JSON.parse(known.output.text).fileChanges, [{ workspace: 'workspace2', path }]);
  assert.equal(unavailable.file, undefined);
  assert.equal(packet.operation.workspace, 'unavailable');
  assert.equal(packet.requestedAccess.environment.networkEnvironment.workspace, 'unavailable');
  assert.deepEqual(packet.evidenceAccess.workspaces.map(binding => binding.handle), ['primary', 'workspace2']);
  assert.doesNotMatch(request.messages[1].content, /private:second-id|private:retired-id/);
  assert.deepEqual(records[0].input, { workspaceId: second.workspaceId, content: source, path });
});

test('reviewer corrects a wrong-root NotFound using the exact workspace/path of the source receipt', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:review-two-roots';
  const second = { workspaceId: 'workspace:other-bound-project', displayName: 'Second project' };
  await createSession(journal, sessionId, [workspaceBinding, second]);
  const path = 'checks/verify.sh', command = 'sh checks/verify.sh';
  const file = 'review-only fixture source', error = { code: 'fs_read_metadata_failed', message: `Cannot inspect ${path}: No such file or directory` };
  const miss = { stage: 'metadata', details: { path, ioKind: 'NotFound', osCode: 2 } };
  const operation = { toolName: 'bash', arguments: { command }, workspaceRoot: '/selected-project', executionScope: 'workspace' };
  const environment = { workspaceId: second.workspaceId, workspaceRoot: operation.workspaceRoot, fileEnvironment: { workspaceId: second.workspaceId } };
  const reads = [], reviews = [], decisions = [];
  let main = 0;
  const prep = reviewerPreparation({ tools: [shell, reviewFileTool], contextWindowTokens: 16384, permissions: { 'agent.permissions.shell': 'review' } });
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    const emit = (id, name, input) => providerEvent(request.requestId, 'tool.call', { callId: id, name, input });
    if (request.purpose === 'approvalReview') {
      reviews.push(request);
      const packet = JSON.parse(request.messages[1].content);
      const receipt = packet.recentObservations.records.find(item => item.toolName === 'fs.read');
      const source = JSON.parse(receipt.input.text);
      assert.deepEqual(source, { workspace: 'workspace2', path });
      assert.deepEqual(receipt.file, source);
      assert.deepEqual(packet.operation, { ...operation, workspace: 'workspace2' });
      assert.equal(packet.requestedAccess.environment.workspace, 'workspace2');
      assert.equal(packet.requestedAccess.environment.fileEnvironment.workspace, 'workspace2');
      assert.doesNotMatch(request.messages[1].content, /workspace:other-bound-project|workspace:test/);
      if (reviews.length === 1) yield emit('review:wrong', 'fs_read', { path }); // Omitted handle is always primary.
      else if (reviews.length === 2) {
        const failure = JSON.parse(request.messages.findLast(message => message.role === 'tool').content);
        assert.deepEqual(failure.error, error);
        assert.equal(failure.result.stage, miss.stage);
        assert.deepEqual(failure.result.details, miss.details);
        assert.equal(failure.result.workspace, 'primary');
        assert.doesNotMatch(failure.result.recovery, /workspace2/, 'the failed read cannot identify the correct root');
        yield emit('review:correct', 'fs_read', source); // Use recorded evidence, not a guessed sibling.
      } else {
        assert.equal(reviews.length, 3);
        assert.equal(request.messages.findLast(message => message.role === 'tool').content, file);
        yield providerEvent(request.requestId, 'assistant.message', { content: JSON.stringify({ decision: 'ask', reason: 'File location resolved; the proposed execution still needs consent.' }) });
      }
    } else if (++main === 1) yield emit('main:source', 'fs_read', { workspace: 'workspace2', path });
    else { assert.equal(main, 2); yield emit('main:proposed', 'bash', { workspace: 'workspace2', command }); }
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    assert.equal(request.nonWorkspaceAuthority, undefined);
    if (request.toolName === 'fs.read') {
      reads.push({ workspaceId: request.input.workspaceId, path: request.input.path });
      assert.equal(request.input.path, path);
      return request.input.workspaceId === second.workspaceId ? completedExecutionReply(request, { content: file })
        : failedExecutionReply(request, miss, error);
    }
    decisions.push(request);
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run the project check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', operation, authorizationContext: environment } };
  } }), prep.port, 'review-two-roots');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Read the source and review the proposed project check.'));
  const state = await waitForProjection(actor, value => value.run?.status === 'waiting' && value.pendingApproval?.preview.review?.decision === 'ask');
  assert.deepEqual(reads, [second, workspaceBinding, second].map(binding => ({ workspaceId: binding.workspaceId, path })));
  assert.equal(decisions.length, 1, 'the Kernel never gets a resumed/authorized shell call');
  assert.deepEqual(state.shellAuthorizations, []);
  assert.deepEqual(reviews.map(request => request.tools), [reviews[0].tools, reviews[0].tools, reviews[0].tools]);
  assert.deepEqual(reviews.map(request => request.messages.slice(0, 2)), [0, 0, 0].map(() => reviews[0].messages.slice(0, 2)));
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'approval.requested').length, 1);
  assert.ok(!events.some(event => event.type === 'approval.resolved'));
  const record = events.find(event => event.type === 'tool.completed' && event.payload.record.outcome === 'failed').payload.record;
  assert.deepEqual(record.output, miss);
  assert.deepEqual(record.error, error);
  assert.equal(record.preparedEffect.workspaceId, workspaceBinding.workspaceId);
});

for (const mode of ['read', 'file', 'permission', 'other-session', 'write-tool', 'native', 'bounded']) test(`approval evidence loop keeps read scope and returns a decision (${mode})`, async t => {
  const journal = new InMemoryCommandJournal(), sessionId = `session:evidence-${mode}`;
  await createSession(journal, sessionId, [workspaceBinding]);
  let main = 0, reviews = 0, reads = 0, executions = 0;
  const prep = reviewerPreparation({ tools: [shell, reviewHistoryTool, reviewFileTool], permissions: { 'agent.permissions.shell': 'review' } });
  const provider = { async *stream(request) {
    if (request.purpose === 'approvalReview') {
      reviews++;
      const final = mode === 'bounded' && reviews === 7;
      assert.deepEqual(request.tools.map(tool => tool.name).sort(), final ? [] : ['fs_read', 'session_read']);
      if (final) assert.equal(request.responseConstraint, 'answerOnly');
      if (reviews === 1 || mode === 'bounded' && reviews <= 6) {
        const name = mode === 'write-tool' ? 'bash' : ['permission', 'file'].includes(mode) ? 'fs_read' : 'session_read';
        const input = mode === 'write-tool' ? { workspace: 'primary', command: 'touch forbidden' }
          : ['permission', 'file'].includes(mode) ? { workspace: 'primary', path: 'AGENTS.md' }
          : { sessionId: mode === 'other-session' ? 'session:unrelated' : sessionId, view: 'messages' };
        if (mode === 'native') yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0,
          item: { type: 'function_call', call_id: 'provider:evidence', name, arguments: JSON.stringify(input) } });
        else yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:evidence', name, input });
      } else {
        assert.equal(reviews, mode === 'bounded' ? 7 : 2);
        const toolResult = request.messages.findLast(message => message.role === 'tool');
        assert.ok(toolResult, 'the evidence/rejection is replayed as a proper tool result');
        if (['read', 'file', 'native', 'bounded'].includes(mode)) assert.match(toolResult.content, /ORIGINAL_USER_LIMIT/);
        else if (mode === 'permission') assert.match(toolResult.content, /approvalRequired/);
        else assert.match(toolResult.content, mode === 'other-session' ? /approval_review_read_scope/ : /provider_tool_alias_unknown/);
        yield providerEvent(request.requestId, 'assistant.message', { content: JSON.stringify({ decision: mode === 'permission' ? 'ask' : 'allow', reason: 'Reviewed the available evidence.' }) });
      }
    } else if (++main === 1) yield providerEvent(request.requestId, 'tool.call', { callId: 'provider:operation', name: 'bash', input: { workspace: 'primary', command: 'make check' } });
    else {
      assert.doesNotMatch(JSON.stringify(request.messages), /ORIGINAL_USER_LIMIT|provider:evidence|approval_review_read_scope/,
        'review evidence must not become working-Agent transcript');
      yield providerEvent(request.requestId, 'assistant.message', { content: 'Done.' });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel({ async execute(request) {
    if (request.toolName === 'session.read') {
      reads++; assert.equal(request.input.sessionId, sessionId);
      return completedExecutionReply(request, { items: [{ role: 'user', content: 'ORIGINAL_USER_LIMIT' }] });
    }
    if (request.toolName === 'fs.read') {
      reads++; assert.equal(request.nonWorkspaceAuthority, undefined);
      if (mode === 'file') return completedExecutionReply(request, { content: 'ORIGINAL_USER_LIMIT from project rules' });
      return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
        status: 'approvalRequired', preview: { summary: 'Read file requires additional permission', effects: ['workspaceRead'], logicalTargets: ['AGENTS.md'], approvalReviewer: 'agent' } };
    }
    if (request.nonWorkspaceAuthority) { executions++; return shellReply(request); }
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'],
        approvalReviewer: 'agent', authorizationContext: context } };
  } }), prep.port, `evidence-${mode}`);
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:start', 'Run make check using the task rules.'));
  await waitForProjection(actor, state => state.run?.status === (mode === 'permission' ? 'waiting' : 'completed'));
  assert.equal(reviews, mode === 'bounded' ? 7 : 2);
  assert.equal(reads, mode === 'bounded' ? 6 : ['read', 'file', 'native', 'permission'].includes(mode) ? 1 : 0);
  assert.equal(executions, mode === 'permission' ? 0 : 1);
  const events = await readEvents(journal, sessionId);
  assert.equal(events.filter(event => event.type === 'approval.requested').length, 1, 'evidence reads never recursively request approval');
  const completedReviews = events.filter(event => event.type === 'provider.turn.settled' && event.payload.purpose === 'approvalReview');
  assert.equal(completedReviews.length, mode === 'bounded' ? 7 : 2);
  assert.ok(completedReviews.every(event => event.payload.outcome === 'completed'));
  if (mode === 'permission') assert.ok(events.some(event => event.type === 'tool.not-executed' && event.payload.reason === 'approvalRequired'));
});

for (const retry of [false, true]) test('approval rechecks newly cited history by sequence without replacing the current selection'
  + (retry ? ' on format retry' : ''), async t => {
  const sessionId = 'session:review-references', journal = new InMemoryCommandJournal();
  await createSession(journal, sessionId, [workspaceBinding]);
  const file = { referenceId: 'reference:notes', workspaceId: workspaceBinding.workspaceId, logicalPath: 'notes.md',
    displayName: 'notes.md', kind: 'file', mediaType: 'text/markdown', byteLength: 32 };
  const reviews = [], queries = [];
  const prep = reviewerPreparation({ tools: [shell, reviewHistoryTool], contextWindowTokens: 16384,
    permissions: { 'agent.permissions.shell': 'review' } });
  let main = 0, reviewing = false, historical;
  prep.port.resolveAttachmentLocations = async ({ sequences }) => {
    if (reviewing) queries.push(sequences);
    return { roots: [{ workspaceId: file.workspaceId, path: '/project' }],
      locations: sequences.map(sequence => ({ sequence, workspaceId: file.workspaceId, referenceId: file.referenceId,
        ...(reviewing && sequence === historical?.sequence ? { error: 'NotFound' } : { path: '/project/notes.md' }) })) };
  };
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    const emit = (name, input) => providerEvent(request.requestId, 'tool.call', { callId: 'provider:' + name, name, input });
    if (request.purpose === 'approvalReview') {
      reviews.push(request);
      if (reviews.length === 1) yield emit('session_read', { sessionId, view: 'messages' });
      else if (retry && reviews.length === 2) yield providerEvent(request.requestId, 'assistant.message', { content: 'invalid' });
      else yield providerEvent(request.requestId, 'assistant.message', { content: JSON.stringify({ decision: 'ask', reason: 'Missing file.' }) });
    } else if (++main === 3) yield emit('bash', { command: 'make check' });
    else yield providerEvent(request.requestId, 'assistant.message', { content: 'Recorded.' });
    yield providerEvent(request.requestId, 'completed', {});
  } }, emptyKernel({ async execute(request) {
    if (request.toolName === 'session.read') {
      return completedExecutionReply(request, { sessionId, view: 'messages', items: [historical] });
    }
    reviewing = true;
    return { schemaVersion: 'achbit.kernel-reply', type: 'tool.execution', requestId: request.requestId, callId: request.callId,
      status: 'approvalRequired', preview: { summary: 'Run make check', effects: ['process'], logicalTargets: ['.'], approvalReviewer: 'agent' } };
  } }), prep.port, 'review-references');
  t.after(() => actor.dispose());
  const submit = (id, text, filesystemReferences) => actor.submit({ ...messageCommand(sessionId, 'command:' + id, text), filesystemReferences });
  await submit('first', 'Old attachment.', [file]);
  await waitForProjection(actor, state => state.run?.status === 'completed' && main === 1);
  const first = (await readEvents(journal, sessionId)).find(event => event.type === 'message.committed');
  historical = { type: first.type, sequence: first.sequence, ...first.payload };
  await submit('middle', 'Check the project.', []);
  await waitForProjection(actor, state => state.run?.status === 'completed' && main === 2);
  await submit('last', 'Run make check.', [file]);
  const state = await waitForProjection(actor, state => state.run?.status === 'waiting' && state.pendingApproval?.preview.review?.decision === 'ask');
  const events = await readEvents(journal, sessionId);
  const current = events.findLast(event => event.type === 'message.committed' && event.payload.role === 'user');
  assert.deepEqual(queries, [[current.sequence], [first.sequence, current.sequence]]);
  assert.equal(reviews.length, retry ? 3 : 2);
  if (retry) {
    assert.deepEqual(reviews[1].messages.slice(1), reviews[2].messages.slice(1));
    assert.deepEqual(reviews[2].tools, []);
  }
  for (const request of reviews) {
    const { userMessages } = JSON.parse(request.messages[1].content);
    assert.deepEqual(userMessages.map(m => m.content), ['Check the project.', 'Run make check.']);
    assert.equal(userMessages[1].filesystemReferences[0].path, '/project/notes.md');
    assert.ok(userMessages.every(m => !('sequence' in m)));
  }
  const result = JSON.parse(reviews[1].messages.findLast(m => m.role === 'tool').content);
  assert.equal(result.items[0].filesystemReferences[0].error, 'NotFound');
  assert.equal(result.items[0].filesystemReferences[0].path, undefined);
  assert.deepEqual(events.find(event => event.type === 'tool.completed').payload.record.output.items, [historical]);
  assert.deepEqual(state.shellAuthorizations, []);
});
