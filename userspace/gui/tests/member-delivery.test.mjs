import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveAttemptDelivery } from '../src/components/collaboration/memberDelivery.ts';

test('the complete first DSH prompt accounts for every character of its delivery without hiding independent identical replies', () => {
  const message = (sequence, role, itemId, text) => ({sequence, kind:'message', role, itemId, text});
  const input = message(10, 'user', 'assignment', 'work');
  const first = message(16, 'assistant', 'progress', '相同');
  const next = message(52, 'assistant', 'repeated', '相同');
  const last = message(64, 'assistant', 'final', '\n结论 🌷');
  const followup = message(78, 'assistant', 'another', last.text);
  const source = [last,input,first,next,{kind:'tool',sequence:60},first,message(71, 'user', 'mail', 'next turn'),followup];
  const attempt = {status:'succeeded', result:'相同相同\n结论 🌷', historySource:{kind:'official',driver:'dsh'}};
  const shown = resolveAttemptDelivery(attempt, source, true);
  assert.deepEqual(shown, {text:last.text,itemId:last.itemId});
  assert.deepEqual([first,next,last,followup].filter(event => event.itemId !== shown.itemId).map(event => event.itemId),
    ['progress','repeated','another']);
  const original = {text:attempt.result,itemId:undefined};
  assert.deepEqual(resolveAttemptDelivery(attempt, source, false), original);
  assert.deepEqual(resolveAttemptDelivery(attempt, [first,next,last], true), original, 'missing assignment boundary');
  assert.deepEqual(resolveAttemptDelivery(attempt, [...source,{...next,text:'changed'}], true), original, 'source sequence conflicts');
  for (const change of [{status:'failed'}, {historySource:{kind:'unavailable',driver:'dsh'}},
    {historySource:{kind:'official',driver:'codex'}}, {result:attempt.result + ' '}, {result:first.text + ' ' + next.text + last.text}]) {
    assert.deepEqual(resolveAttemptDelivery({...attempt,...change}, source, true), {text:change.result ?? attempt.result,itemId:undefined});
  }
  assert.deepEqual(resolveAttemptDelivery({...attempt,deliveryItemId:'official-final'},source,false),
    {text:attempt.result,itemId:'official-final'});
});
