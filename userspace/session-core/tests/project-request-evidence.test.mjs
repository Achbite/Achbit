import assert from 'node:assert/strict';
import test from 'node:test';
import { agentOperationDefinitions, decodeAgentOperation } from '../dist/local-agent/sessionControls.js';
import { journalModelViews } from '../dist/local-agent/modelView.js';
import { projectOperation } from '../dist/local-agent/projectMailbox.js';
import { messageCommand, readEvents, waitForAbort, waitUntil } from './local-agent-fixtures.mjs';
import { answer, call, completed, done, serviceFixture } from './support/agentWakeFixture.mjs';

const inspect = { action: 'projectInspect', taskId: 'task:inspect', attemptId: 'attempt:current' };

test('project inspection discovers the Host evidence fields without accepting caller-supplied evidence', async () => {
  const operations = agentOperationDefinitions({ messaging: true, delegation: true, continuation: false }, { project: true });
  const definition = operations.find(item => item.action === 'projectInspect');
  for (const field of ['userRequest', 'version', 'supplements']) {
    assert.throws(() => decodeAgentOperation({ ...inspect, [field]: 'untrusted' }));
    assert.equal(definition.inputSchema.properties[field], undefined);
  }
  const hidden = await projectOperation(async () => ({ task: { id: inspect.taskId, title: '检查并修复', attempts: [] } }),
    { projectId: 'p', memberId: 'planner' }, 's', 'r', 'inspect', inspect, new AbortController().signal);
  assert.equal(hidden.userRequest, undefined);
  assert.match(definition.description, /userRequest\.version/);
  assert.match(definition.description, /userRequest\.supplements/);
});

test('a review returns its recorded message IDs and version without accepting replacements', async () => {
  const source = { sessionId: 's', runId: 'r', messageId: 'original' };
  const basis = { source, version: 'revision-two', messageIds: ['original', 'answer'] };
  const review = { status: 'accepted', decisionId: 'signature', inspectionBasis: basis, reviewBasis: basis };
  const operation = { ...inspect, action: 'projectReview', decisionId: review.decisionId, decision: 'accept', note: '已核验' };
  assert.throws(() => decodeAgentOperation({ ...operation, reviewBasis: basis }));
  const result = await projectOperation(async (action, query) => {
    assert.equal(action, 'task.review');
    assert.equal(query.reviewBasis, undefined);
    return { id: inspect.taskId, attempts: [{ id: inspect.attemptId, review }] };
  }, { projectId: 'p', memberId: 'planner' }, 's', 'r', 'sign', operation, new AbortController().signal);
  assert.deepEqual(result.review, review);
});

for (const mode of ['wait', 'continue']) test(`inspection keeps both request versions across a ${mode} question`, async t => {
  const sessionId = 'session:inspection-' + mode;
  const text = '只分析，不改代码';
  const prompt = '需要列出哪些风险？';
  const response = '仅列出与权限有关的风险。';
  const unrelated = '另一个任务请使用中文。';
  const receipts = [];
  const rpc = async (action, input, signal) => {
    if (action === 'project.context') return { projectId: 'p', memberId: 'planner' };
    if (action === 'message.wait') await waitForAbort(signal);
    if (action === 'message.recv' || action === 'message.wait') return { throughSequence: 0, deliveries: [] };
    assert.equal(action, 'attempt.read');
    assert.equal(input.sessionId, sessionId);
    assert.equal(input.taskId, inspect.taskId);
    assert.equal(input.attemptId, inspect.attemptId);
    const events = await readEvents(live.journal, sessionId);
    const run = events.find(e => e.type === 'run.started');
    assert.equal(input.runId, run.runId);
    const source = { sessionId, runId: run.runId, messageId: run.payload.inputMessageId };
    // The Host owns the version and supplement selection. Bind this synthetic
    // reply to the actual Session IDs so the test also checks the journal links.
    const supplements = [];
    if (receipts.length) {
      const question = events.find(e => e.type === 'interaction.requested');
      const resolved = events.find(e => e.type === 'interaction.resolved');
      const accepted = events.find(e => e.type === 'input.accepted' && e.payload.commandId === resolved.payload.commandId);
      const message = events.find(e => e.type === 'message.committed' && e.payload.messageId === accepted.payload.messageId);
      assert.equal(resolved.payload.interactionId, question.payload.interactionId);
      assert.equal(question.payload.prompt, prompt);
      assert.equal(resolved.payload.response, response);
      assert.equal(accepted.payload.text, response);
      assert.equal(message.payload.content, response);
      assert.equal(message.payload.role, 'user');
      assert.ok([question, resolved, message].every(e => e.runId === input.runId));
      assert.ok(question.sequence < resolved.sequence && resolved.sequence < message.sequence);
      assert.ok(accepted.sequence < message.sequence);
      assert.equal(accepted.sequence < resolved.sequence, mode === 'wait');
      assert.ok(events.some(e => e.type === 'message.committed' && e.runId === input.runId && e.payload.content === unrelated));
      supplements.push({ messageId: message.payload.messageId, interactionId: resolved.payload.interactionId,
        prompt, text: response, sequence: message.sequence });
    }
    const userRequest = { source, text, version: receipts.length ? 'revision-two' : 'revision-one', supplements };
    receipts.push(structuredClone(userRequest));
    const basis = { source, version: 'revision-one', messageIds: [source.messageId] };
    const review = { status: 'accepted', decisionId: 'published', inspectionBasis: basis, reviewBasis: basis };
    return { userRequest, task: { id: input.taskId, title: '检查并修复', attempts: [{ id: 'old', result: 'previous draft' }] },
      attempt: { id: input.attemptId, result: '只读分析', review }, ...(mode === 'wait' ? { directDelivery: { status: 'delivered' } } : {}) };
  };
  const live = await serviceFixture(t, sessionId, async function* ({ request, turn }) {
    const afterReply = mode === 'wait' ? 3 : 4;
    if (turn === 1 || turn === afterReply) {
      yield call(request, turn === 1 ? 'original' : 'recheck', 'agent', inspect);
    } else if (turn === 2) {
      const control = request.tools.find(tool => tool.inputSchema.properties?.allowFreeform);
      yield call(request, 'clarify', control.name, { kind: 'question', mode, prompt, allowFreeform: true });
    } else if (mode === 'continue' && turn === 3) {
      yield answer(request, '已完成独立检查。');
    } else {
      assert.equal(turn, afterReply + 1);
      yield answer(request, '风险清单已完成。');
    }
    yield done(request);
  }, { collaboration: rpc });
  await live.service.submit({ schemaVersion: 'achbit.command.v3', type: 'session.collaboration.set',
    sessionId, commandId: 'role', role: 'planner' });
  await live.service.submit(messageCommand(sessionId, 'initial', text));
  await waitUntil(async () => (await live.service.snapshot(sessionId)).run?.status === 'waiting', 'question waiting');
  const question = (await live.service.snapshot(sessionId)).pendingInteraction;
  await live.service.submit(messageCommand(sessionId, 'other', unrelated));
  const reply = await live.service.submit({ schemaVersion: 'achbit.command.v3', type: 'interaction.respond',
    sessionId, runId: question.runId, commandId: 'explicit-answer', interactionId: question.interactionId, response });
  assert.equal(reply.status, 'accepted');
  await completed(live.service, sessionId);

  assert.equal(receipts.length, 2);
  const last = live.requests.get(sessionId).at(-1);
  const events = await readEvents(live.journal, sessionId);
  const frozen = journalModelViews(events).contributions;
  const reads = events.filter(e => e.type === 'agent.control.completed' && e.payload.operation.action === 'projectInspect');
  assert.equal(reads.length, 2);
  for (const [index, read] of reads.entries()) {
    const result = read.payload.result;
    assert.deepEqual(result.userRequest, receipts[index]);
    assert.equal(result.task.title, '检查并修复');
    assert.equal(result.attempt.result, '只读分析');
    const tool = last.messages.find(m => m.role === 'tool' && m.providerCallId === read.payload.providerCallId);
    const shown = JSON.parse(tool.content);
    assert.deepEqual(shown.userRequest, receipts[index]);
    const { source, version } = receipts[0];
    const original = { source, version, messageIds: [source.messageId] };
    assert.deepEqual(shown.attempt.review, { status: 'accepted', decisionId: 'published',
      inspectionBasis: original, reviewBasis: original });
    assert.doesNotMatch(tool.content, /previous draft|另一个任务/);
    assert.equal(frozen.get('agent-control:' + read.callId).message.content, tool.content);
  }
});
