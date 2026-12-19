import assert from 'node:assert/strict';
import test from 'node:test';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('a pet offer is sent only after claim and its receipt is never retried as a rejection', async t => {
  const [{ dispatchPetQuickMessage }, { ConversationRequestError }] = await loadGuiModules(t, [
    '/src/ui-plugins/composer-pet/usePetQuickMessage.ts', '/src/services/localAgentApi.ts',
  ]);
  const errors = [];
  t.mock.method(console, 'error', (...args) => errors.push(args));
  const offer = { request: 17, text: 'private draft' };
  const claim = ['achbit_pet_quick_claim', { request: 17 }];
  const reply = session => ['achbit_pet_quick_reply', { request: 17, session }];
  async function run({ claimed = true, claimError, sendError, replyError } = {}) {
    const calls = [];
    errors.length = 0;
    await dispatchPetQuickMessage(offer, async (name, args) => {
      calls.push([name, args]);
      if (name === claim[0]) {
        if (claimError) throw claimError;
        return claimed;
      }
      if (replyError) throw replyError;
    }, async text => {
      assert.equal(text, offer.text);
      calls.push('send');
      if (sendError) throw sendError;
      return 'session:private';
    });
    assert.doesNotMatch(JSON.stringify(errors), /private/);
    for (const argument of errors.flat()) {
      assert.ok(typeof argument === 'string' || typeof argument === 'number');
      assert.doesNotMatch(String(argument), /private/);
    }
    return calls;
  }
  assert.deepEqual(await run({ claimed: false }), [claim]);
  assert.deepEqual(errors, []);
  assert.deepEqual(await run({ claimError: 'main thread closed' }), [claim]);
  assert.match(JSON.stringify(errors), /claim.*17.*main thread closed/);
  assert.deepEqual(await run({ sendError: Error('llm_profile_unavailable') }), [claim, 'send', reply(null)]);
  assert.match(JSON.stringify(errors), /submission.*17.*llm_profile_unavailable/);
  assert.deepEqual(await run({ sendError: Error('private draft'), replyError: 'receipt lost' }), [claim, 'send', reply(null)]);
  assert.match(JSON.stringify(errors), /rejection.*17.*receipt lost/);
  assert.deepEqual(await run({ replyError: 'receipt lost' }), [claim, 'send', reply('session:private')]);
  assert.match(JSON.stringify(errors), /acceptance.*17.*receipt lost/);
  const invalid = new ConversationRequestError('conversation_response_invalid', 'private draft', 200);
  assert.deepEqual(await run({ sendError: invalid }), [claim, 'send', reply(null)]);
  assert.match(JSON.stringify(errors), /submission.*17.*conversation_response_invalid/);
  assert.deepEqual(await run({ sendError: Error('private_draft') }), [claim, 'send', reply(null)]);
  assert.deepEqual(await run({ replyError: 'cannot reply to session:private' }), [claim, 'send', reply('session:private')]);
  assert.deepEqual(await run({ claimError: Error('private draft') }), [claim]);
  assert.deepEqual(await run(), [claim, 'send', reply('session:private')]);
  assert.deepEqual(errors, []);
});
