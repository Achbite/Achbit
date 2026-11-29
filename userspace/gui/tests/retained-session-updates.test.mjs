// TCR: T-043-Session_Switch_Review-20261128/TCR-background.md
import assert from 'node:assert/strict';
import test from 'node:test';
import { waitUntil } from '../../session-core/tests/local-agent-fixtures.mjs';
import { reader, history, pause } from './complete-reading-fixture.mjs';

function live(id, text = id) {
  const p = history(id, 1); p.run.status = 'running';
  p.assistantDraft = { runId: p.run.runId, turnId: 'turn:' + id, blocks: [{ kind: 'message', streamId: 'stream:' + id, content: text }] };
  return p;
}
const draft = p => p?.assistantDraft?.blocks[0].content;
const retained = (f, id) => f.store.getState().retainedProjections().find(p => p.sessionId === id);

test('two hidden live Sessions warm from their own changes; navigation bypasses unrelated work and shows the warm delta synchronously', async t => {
  const a = live('a'), b = live('b'), c = history('c', 1), cold = live('unvisited');
  const flights = [];
  const f = await reader(t, [a,b,c,cold], (id, init) => {
    const flight = { id, signal: init.signal, ...Promise.withResolvers() }; flights.push(flight); return flight.promise;
  });
  for (const p of [a,b,c]) { const open = f.open(p.sessionId); flights.at(-1).resolve(p); await open; }
  const selected = f.store.getState().projection, change = id => f.store.getState().observeHistory('change', id);
  for (let i = 0; i < 10; i++) { change('a'); change('b'); change('unvisited'); }
  await waitUntil(() => flights.length > 3, 'a background sample');
  assert.deepEqual(flights.slice(3).map(x => x.id), ['a'], 'only one background transport starts');
  flights[3].resolve(live('a','A received while hidden'));
  await waitUntil(() => flights.length > 4, 'the other retained Session');
  assert.equal(flights[4].id,'b');
  assert.equal(f.store.getState().projection,selected); assert.equal(draft(retained(f,'a')), 'A received while hidden');
  assert.deepEqual(f.store.getState().retainedProjections().map(p => p.sessionId), ['a','b','c'], 'background updates are not visits');
  const open = f.open('a'); assert.equal(draft(f.store.getState().projection), 'A received while hidden');
  assert.equal(f.store.getState().loading,false); assert.equal(flights[5].id,'a', 'foreground read starts despite pending B');
  flights[5].resolve(live('a','foreground A')); await open;
  flights[4].resolve(live('b','background B')); await waitUntil(() => draft(retained(f,'b')) === 'background B', 'B cache update');
  assert.equal(draft(f.store.getState().projection), 'foreground A'); assert.equal(flights.length,6);
});

test('late same-revision events are coalesced without losing the last hidden update', async t => {
  const a = live('a'), b = history('b',1), flights = [];
  const f = await reader(t,[a,b],id => {
    if (id === 'b') return b;
    const flight = Promise.withResolvers(); flights.push(flight); return flight.promise;
  });
  const opening = f.open('a'); flights[0].resolve(a); await opening; await f.open('b');
  const change = () => f.store.getState().observeHistory('change','a'); change();
  for (let n = 1; n <= 2; n++) {
    await waitUntil(() => flights.length === n+1,'a bounded sample');
    for (let i = 0; i < 5; i++) change();
    flights[n].resolve(live('a','prefix-' + n));
  }
  await waitUntil(() => flights.length === 4,'last coalesced sample');
  const final = history('a',1); final.messages[1].content = 'hidden run settled'; flights[3].resolve(final);
  await waitUntil(() => retained(f,'a')?.run.status === 'completed','canonical settlement');
  assert.equal(f.store.getState().sessionId,'b'); assert.equal((await f.open('a')).projection.messages[1].content,'hidden run settled');
  assert.equal(flights.length,4,'a verified completed snapshot has no return read');
});

for (const boundary of ['eviction','recreation','removal','gap','dependency']) test(`retirement by ${boundary} discards an outstanding hidden read even if the transport ignores abort`, async t => {
  const a = live('a'), rest = Array.from({length:6},(_,i) => history('s'+i,1));
  if (boundary === 'dependency') a.agentChildren = [{ agentSessionId:'child', displayName:'Child', closed:false, capabilities:{messaging:'parent',continuation:true,delegation:true} }];
  let reads=0, signal; const held=Promise.withResolvers();
  const f=await reader(t,[a,...rest],(id,init)=>{
    if(id !== 'a') return rest.find(p => p.sessionId === id);
    if (++reads === 1) return a; signal=init.signal; return held.promise;
  });
  await f.open('a'); await f.open('s0'); const s=f.store.getState(); s.observeHistory('change','a');
  await waitUntil(()=>signal,'hidden transport');
  if(boundary === 'eviction') for(const p of rest.slice(1)) await f.open(p.sessionId);
  if(boundary === 'recreation' || boundary === 'removal') f.store.setState({catalog:{...s.catalog,sessions:s.catalog.sessions.flatMap(item=>item.id!=='a'?[item]:boundary==='removal'?[]:[{...item,createdAt:'new instance'}])}});
  if(boundary === 'gap') { s.observeHistory('closed'); s.observeHistory('ready'); }
  if(boundary === 'dependency') s.observeHistory('change','child');
  assert.ok(signal.aborted); assert.equal(retained(f,'a'),undefined);
  held.resolve(live('a','retired')); await pause();
  assert.equal(retained(f,'a'),undefined); assert.equal(f.store.getState().error,null); assert.equal(reads,2);
});

test('a window authentication failure from a hidden read also retires an outstanding foreground selection', async t => {
  const a = live('a'), b = history('b', 1), c = history('c', 1);
  const denial = Promise.withResolvers(), late = Promise.withResolvers(); let reads = 0, foreground;
  const f = await reader(t, [a,b,c], (id,init) => {
    if (id === 'a') return ++reads === 1 ? a : denial.promise;
    if (id === 'b') return b;
    foreground = init.signal; return late.promise;
  });
  await f.open('a'); await f.open('b'); f.store.getState().observeHistory('change','a');
  await waitUntil(() => reads === 2,'background A');
  const opening = f.open('c'); denial.resolve(new Response(null, { status: 401 }));
  await waitUntil(() => foreground.aborted,'foreground C cancellation'); late.resolve(c); await opening;
  assert.deepEqual(f.store.getState().retainedProjections(), []);
  assert.equal(f.store.getState().projection, null); assert.match(f.store.getState().error, /401/);
});

for (const status of [403,404,503,401]) test(`hidden HTTP ${status} respects session vs window scope and does not authorize old data`, async t => {
  const a=live('a'), b=history('b',1); let reads=0;
  const f=await reader(t,[a,b],id=>id==='b'?b:++reads===1?a:reads===2?new Response(null,{status}):live('a','available again'));
  await f.open('a'); const visible=(await f.open('b')).projection;
  f.store.getState().observeHistory('change','a'); await waitUntil(()=>reads===2,'hidden access check'); await pause();
  if(status===401) {
    assert.deepEqual(f.store.getState().retainedProjections(),[]); assert.equal(f.store.getState().projection,null);
    assert.equal(f.store.getState().errorSource,'projection');
  } else {
    assert.equal(f.store.getState().projection,visible); assert.equal(f.store.getState().error,null);
    assert.equal(!!retained(f,'a'),status===503);
  }
  const open=f.open('a'); assert.equal(!!f.store.getState().projection,status===503); await open;
  assert.equal(draft(f.store.getState().projection),'available again'); assert.equal(reads,3);
});
