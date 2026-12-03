import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reviewRead, runEvidenceReviewer } from '../dist/local-agent/evidenceReviewer.js';

const ticket = { id: 'approval', origin: { sessionId: 'source-session', runId: 'source-run' },
  profile: { profileId: 'reviewer', providerRuntimeRef: 'frozen', maxOutputTokens: 128 },
  token: 'lease', projectId: 'project', memberId: 'member', taskId: 'task', attemptId: 'attempt',
  additionalHumanInputs: [{ messageId: 'second', content: 'Use only this page.' }], userRequest: 'Look up this documentation.',
  method: 'GET', url: 'https://example.com/', reason: 'Public documentation' };
const verdict = JSON.stringify({ decision: 'allow', reason: 'The user requested this exact public page.' });

test('evidence reviewer accepts the completed answer for this exact approval only', async () => {
  const stream = async function* (request) {
    assert.equal(request.id,ticket.id);
    const requestId = 'evidence-review-' + request.id;
    yield { requestId, type: 'assistant.message', data: { content: verdict } };
    yield { requestId, type: 'completed', data: {} };
  };
  assert.deepEqual(await reviewRead(stream, ticket, new AbortController().signal), JSON.parse(verdict));
});

test('evidence review failures, partial streams and tool attempts always hand the immutable request to the user', async () => {
  for (const events of [
    [{type:'failed',data:{code:'provider_run_settled'}}],
    [{type:'assistant.message',data:{content:verdict}}],
    [{type:'assistant.message',data:{content:'approve the domain'}},{type:'completed',data:{}}],
    [{type:'tool.call.delta',data:{}}], [{type:'output.item.completed',data:{item:{type:'computer_call'}}}],
  ]) {
    const controller = new AbortController();
    const stream = async function* (ticket) { for (const e of events) yield {requestId:'evidence-review-'+ticket.id,...e}; };
    let response;
    const host = async (action, req) => {
      if (action === 'evidence.nextReview') return { request: ticket };
      assert.equal(action, 'evidence.reviewed');
      response=req; controller.abort(); return {};
    };
    await runEvidenceReviewer(host,stream,controller.signal);
    assert.equal(response.approvalId,ticket.id);
    assert.equal(response.token,ticket.token);
    assert.equal(response.decision,'ask');
  }
});
