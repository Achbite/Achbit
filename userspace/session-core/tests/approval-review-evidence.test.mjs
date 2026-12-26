import test from 'node:test';
import assert from 'node:assert/strict';
import { emptySessionState } from '../dist/index.js';
import { prepareApprovalReview } from '../dist/local-agent/approvalReview.js';
import { runtimeSnapshot, workspaceBinding } from './local-agent-fixtures.mjs';

function fixture(toolName, input, records) {
  const sessionId = 'session:evidence', runId = 'run:evidence', callId = 'call:evidence';
  const events = [
    { type: 'message.committed', payload: { role: 'user', messageId: 'message:task', content: 'Verify the isolated Debug instance. Keep the standard instance unchanged.' } },
    { type: 'run.started', runId, payload: { inputMessageId: 'message:task' } },
    ...records.map((record, index) => ({ type: 'tool.completed', runId: record.runId ?? runId,
      payload: { record: { recordId: `record:${index}`, callId: `call:${index}`, completedAt: '123', outcome: 'completed', ...record } } })),
    { type: 'tool.requested', runId, callId, payload: { toolName, input } },
  ].map((event, index) => ({ sessionId, sequence: index + 1, ...event }));
  const snapshot = { events, state: { ...emptySessionState(sessionId), run: { runId, workspaceBindings: [workspaceBinding] } } };
  const approval = { runId, callId, preview: { operation: { toolName, arguments: input }, effects: ['process'], logicalTargets: ['.'] } };
  return { snapshot, prepare() {
    const result = prepareApprovalReview(snapshot, runtimeSnapshot(runId), approval, 'request:review');
    return { ...result, packet: JSON.parse(result.request.messages[1].content) };
  } };
}

test('review includes successful script writes and subsequent edits instead of only their filenames', () => {
  const content = '# Isolated instance validation\n' + '# original source\n'.repeat(110) + 'print("verified")\n';
  const write = { toolName: 'fs.write', input: { path: 'checks/verify.py', workspaceId: 'workspace:test', content }, output: { saved: true } };
  const edit = { toolName: 'fs.edit', input: { path: 'checks/verify.py', edits: [{ oldText: 'verified', newText: 'finished' }] }, output: { patched: true } };
  const f = fixture('bash', { command: 'python3 checks/verify.py' }, [write, edit]);
  const before = structuredClone(f.snapshot);
  const { packet, receipt } = f.prepare();
  const { workspaceId, ...writeArgs } = write.input;
  assert.deepEqual(packet.recentObservations.records.map(record => JSON.parse(record.input.text)), [{ ...writeArgs, workspace: 'primary' }, edit.input]);
  assert.equal(f.snapshot.events.find(event => event.type === 'tool.completed').payload.record.input.workspaceId, workspaceId);
  assert.ok(packet.recentObservations.records.every(record => !record.input.truncated));
  assert.equal(packet.grant, 'thisCallOnly');
  assert.deepEqual(JSON.parse(receipt.reviewInput.content), packet);
  assert.deepEqual(f.snapshot, before);
});

test('review retains file-read coverage and failed write outcomes without inventing complete script evidence', () => {
  const f = fixture('bash', { command: 'python3 checks/verify.py' }, [
    { toolName: 'fs.read', input: { path: 'checks/verify.py', startLine: 20 },
      output: { content: 'tail only', startLine: 20, endLine: 28, truncated: true, byteTruncated: false } },
    { toolName: 'fs.write', input: { path: 'checks/verify.py', content: 'x'.repeat(7000) }, outcome: 'failed', error: { message: 'read only' } },
  ]);
  const evidence = f.prepare().packet.recentObservations.records;
  assert.equal(evidence[0].output.text, 'tail only');
  assert.equal(evidence[0].sourceCoverage.startLine, 20);
  assert.equal(evidence[0].sourceCoverage.truncated, true);
  assert.equal(evidence[1].outcome, 'failed');
  assert.equal(evidence[1].input.truncated, true);
  assert.match(evidence[1].error.text, /read only/);
});

test('review budgets unrelated receipts before script evidence and preserves original user restrictions', () => {
  const content = '# script\n'.repeat(150) + 'print("isolated")';
  const f = fixture('bash', { command: 'cd checkout && python3 checks/verify.py' }, [
    { toolName: 'fs.write', input: { path: 'checkout/checks/verify.py', content }, output: { saved: true } },
    ...Array.from({ length: 6 }, (_, i) => ({ toolName: 'fs.read', input: { path: `logs/${i}.log` }, output: { content: 'log'.repeat(2000) } })),
  ]);
  const { packet, request } = f.prepare();
  assert.ok(packet.recentObservations.omittedRecords > 0);
  assert.equal(JSON.parse(packet.recentObservations.records.find(record => record.toolName === 'fs.write').input.text).content, content);
  assert.match(packet.userMessages[0].content, /standard instance unchanged/);
  assert.ok(request.messages.reduce((n, message) => n + message.content.length, 0) <= 18000);
});

test('a child review receives prior coordinator updates as evidence, not user instructions or permission', () => {
  const f = fixture('container', { action: 'exec', container: 'fixture', command: 'make check' }, []);
  const { snapshot } = f, { sessionId, run } = snapshot.state;
  const owner = 'session:coordinator', parent = 'session:parent';
  snapshot.state.agentContext = { ownerSessionId: owner, parentSessionId: parent };
  const call = snapshot.events.pop();
  const update = (sourceSessionId, text, runId = run.runId) => ({ type: 'agent.message.received', sessionId,
    runId, sequence: snapshot.events.length + 1, payload: { sourceSessionId, text } });
  snapshot.events.push(update(owner, 'The fixture is ready.', 'run:previous'));
  snapshot.events.push(update('session:peer', 'Peer report.'));
  snapshot.events.push(update(owner, 'The input is ready.'));
  snapshot.events.push(update(parent, 'Use the fixture already built.'));
  snapshot.events.push({ ...call, sequence: snapshot.events.length + 1 });
  snapshot.events.push(update(owner, 'Arrived after this request.'));
  const { packet, receipt } = f.prepare();
  assert.deepEqual(packet.delegation.updates.map(({ sourceSessionId, text }) => [sourceSessionId, text]),
    [[owner, 'The input is ready.'], [parent, 'Use the fixture already built.']]);
  assert.equal(packet.userMessages.length, 1);
  assert.equal(packet.userMessages[0].source, 'delegatedTask');
  assert.deepEqual(packet.grant, 'thisCallOnly');
  assert.deepEqual(JSON.parse(receipt.reviewInput.content).delegation, packet.delegation);
  assert.doesNotMatch(JSON.stringify(packet), /Peer report|after this request|fixture is ready/);
  delete snapshot.state.agentContext;
  assert.equal(f.prepare().packet.delegation, undefined, 'ordinary review does not import collaborator history');
});

test('desktop review compares candidates in the input units of this run only', () => {
  const a = { elementId: 'element:2', bounds: { x: 120, y: 120, width: 20, height: 20 }, boundsWindowPoints: { x: 60, y: 60, width: 10, height: 10 } };
  const record = { toolName: 'computer.control', input: { action: 'observe' }, output: { app: 'qa', observationId: 'o', elements: [a], coordinateSpace: 'window screenshot pixels' } };
  const args = { action: 'click', app: 'qa', observationId: 'o', x: 65, y: 65 };
  const inspect = (extra, row = record) => fixture('computer.control', { ...args, ...extra }, [row]).prepare().packet.observedTarget;
  assert.deepEqual(inspect({ coordinateSpace: 'windowPoints' }).elementsAtPoint, [a]);
  assert.deepEqual(inspect({}).elementsAtPoint, []);
  assert.equal(inspect({ coordinateSpace: 'windowPoints' }, { ...record, runId: 'run:previous' }), undefined);
  assert.equal(inspect({}, { ...record, output: { ...record.output, coordinateSpace: 'windowPoints' } }).elementsAtPoint, undefined);
});

test('capture review uses the exact window from the latest current-run list, without exposing unrelated windows', () => {
  const window = { windowId: 42, owner: 'Achbit-Debug', pid: 123, title: 'Debug test', bounds: { x: 0, y: 0, width: 900, height: 600 } };
  const listed = windows => ({ toolName: 'computer.control', input: { action: 'listWindows' }, output: { windows } });
  const f = fixture('computer.control', { action: 'capture', windowId: 42 }, [listed([window, { windowId: 99, title: 'Unrelated private window' }])]);
  const { packet } = f.prepare();
  assert.deepEqual(packet.observedTarget.window, window);
  assert.equal(packet.observedTarget.observation.recordId, 'record:0');
  assert.doesNotMatch(JSON.stringify(packet), /Unrelated private window/);
  for (const newer of [listed([]), { ...listed([window]), outcome: 'failed', error: { message: 'list failed' } }]) {
    assert.equal(fixture('computer.control', { action: 'capture', windowId: 42 }, [listed([window]), newer]).prepare().packet.observedTarget, undefined);
  }
  assert.equal(fixture('computer.control', { action: 'capture', windowId: 42 }, [{ ...listed([window]), runId: 'run:previous' }]).prepare().packet.observedTarget, undefined);
});

test('a structured file operation ranks the exact path ahead of newer same-name evidence', () => {
  const paths = ['target', 'b', 'c', 'd', 'e'].map(dir => dir + '/AGENTS.md');
  const f = fixture('fs.edit', { path: paths[0], workspaceId: 'workspace:test' }, [
    ...paths.map(path => ({ toolName: 'fs.read', input: { path, workspaceId: 'workspace:test' }, output: { content: path } })),
    { toolName: 'fs.read', input: { path: paths[0], workspaceId: 'workspace:other' }, output: { content: 'other' } },
  ]);
  const { records } = f.prepare().packet.recentObservations;
  assert.equal(records.length, 4);
  assert.equal(records.at(-1).output.text, paths[0]);
  assert.equal(JSON.parse(records.at(-1).input.text).workspace, 'primary');
});
