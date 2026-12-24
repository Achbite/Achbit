import test from 'node:test';
import assert from 'node:assert/strict';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import { assertRuntimeContract } from './support/runtimeContract.mjs';
import { actorWith, createSession, fakeRunPreparation, emptyKernel, workspaceBinding,
  providerEvent, messageCommand, waitForProjection, readEvents, runtimeSnapshot } from './local-agent-fixtures.mjs';

test('runtime snapshots keep project roles and reviewer outcomes mutually exclusive', () => {
  const runtime = runtimeSnapshot('run:exclusions');
  const validate = fields => assertRuntimeContract('RunRuntimeSnapshot', { ...runtime, ...fields });
  validate({});
  for (const role of [{ classicWorker: true }, { dutyReadOnly: true }]) {
    validate({ projectAssignment: true, ...role });
    assert.throws(() => validate(role), /projectAssignment/u);
  }
  const approvalReviewer = runtime.provider;
  const approvalReviewerError = { code: 'reviewer_unavailable', message: 'Reviewer unavailable' };
  validate({ approvalReviewer });
  validate({ approvalReviewerError });
  validate({ projectAssignment: true, classicWorker: true, approvalReviewer });
  validate({ projectAssignment: true, dutyReadOnly: true, approvalReviewerError });
  assert.throws(() => validate({ approvalReviewer, approvalReviewerError }), /must NOT be valid/u);
  assert.throws(() => validate({ projectAssignment: true, classicWorker: true, dutyReadOnly: true }), /must NOT be valid/u);
});

test('the public schema validates Session producers and rejects missing execution identities', async t => {
  const journal = new InMemoryCommandJournal(), sessionId = 'session:public-contract';
  await createSession(journal, sessionId, [workspaceBinding]);
  let sent;
  const actor = actorWith(journal, sessionId, { async *stream(request) {
    sent = request;
    const text = providerEvent(request.requestId, 'text.delta', { text: 'Current contract.' });
    const completed = providerEvent(request.requestId, 'completed', {});
    assertRuntimeContract('ProviderEvent', text);
    assertRuntimeContract('ProviderEvent', completed);
    yield text; yield completed;
  } }, emptyKernel(), fakeRunPreparation().port, 'public-contract');
  t.after(() => actor.dispose());
  await actor.submit(messageCommand(sessionId, 'command:public-contract', 'Inspect the current contract.'));
  const projection = await waitForProjection(actor, value => value.run?.status === 'completed');
  for (const event of await readEvents(journal, sessionId)) {
    if (event.runId) {
      const missingRun = structuredClone(event);
      delete missingRun.runId;
      assert.throws(() => assertRuntimeContract('SessionEvent', missingRun), /runId/);
    }
  }
  const missingHostedTools = structuredClone(sent);
  delete missingHostedTools.hostedTools;
  assert.throws(() => assertRuntimeContract('ProviderRequest', missingHostedTools), /hostedTools/);
  const unknownProjectionFact = { ...projection, inferredSuccess: true };
  assert.throws(() => assertRuntimeContract('SessionProjection', unknownProjectionFact), /inferredSuccess/);
});
