import test from 'node:test';
import assert from 'node:assert/strict';
import { HttpCommandJournal } from '../dist/local-agent/httpPorts.js';
import { readSessionEvents } from '../dist/local-agent/conversationRead.js';

const sid = 'session:transport';
const event = { type:'message.committed', schemaVersion:'achbit.session-event.v5', sessionId:sid, sequence:2,
  payload:{role:'user',content:'读🦉\n\u001e "quoted" ' + '文字'.repeat(1024)} };
const settings = {'agent.permissions.shell':'ask','agent.permissions.workspaceMutation':'plan'};
const permissions = {[sid]:{revision:4,settings}};
const frame = value => '\u001e' + JSON.stringify(value,null,2) + '\n';

function sequence(text, width) {
  const bytes = Buffer.isBuffer(text) ? text : Buffer.from(text);
  let cursor = 0;
  return new Response(new ReadableStream({pull(controller) {
    if (cursor >= bytes.length) { controller.close(); return; }
    const end = Math.min(bytes.length, cursor + width);
    controller.enqueue(bytes.subarray(cursor,end)); cursor=end;
  }}), {headers:{'content-type':'application/json-seq'}});
}

test('negotiated journal reads validate all frames before exposing events or permissions and can retry', async () => {
  let reply;
  const journal = new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'secret',fetchImpl:async (url,init) => {
    assert.equal(new URL(url).searchParams.get('after'),'1');
    assert.equal(init.headers.accept,'application/json-seq');
    assert.equal(init.headers['x-achbit-session-service-token'],'secret');
    return reply;
  }});
  const delivered = [];
  journal.subscribePermissions(sid, value => delivered.push(value));
  const valid = frame(event)+frame({count:1,permissions});
  for (const damaged of [frame(event),valid.slice(0,-1),valid+frame(event),frame(event)+frame({count:2,permissions}),
    frame(event)+frame({count:1,permissions:null}),frame(event)+frame({count:1,permissions:{...permissions,other:{revision:-1,settings}}}),frame(event)+'\u001e{broken}\n',Buffer.from([30,0xff,10])]) {
    reply=sequence(damaged,71);
    await assert.rejects(journal.read(sid,1)[Symbol.asyncIterator]().next(),/journal_sequence_invalid/);
    assert.deepEqual(delivered,[]);
  }
  for (const width of [3,65536]) {
    reply=sequence(valid,width);
    const read=journal.read(sid,1)[Symbol.asyncIterator]();
    assert.deepEqual(await read.next(), {value:event,done:false});
    assert.equal(delivered.length,1);
    assert.equal(delivered[0]['agent.permissions.workspaceMutation'],'plan');
    assert.equal((await read.next()).done,true);
  }
  reply=sequence(frame({count:0,permissions:{}}),11);
  assert.equal((await journal.read(sid,1)[Symbol.asyncIterator]().next()).done,true);
});

test('sequence framing reads only the byte windows published by the transport', async () => {
  const journal = new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'fixture',fetchImpl:async () => {
    const bytes = Buffer.from(frame(event)+frame({count:1,permissions}));
    // Both excluded ends contain invalid record bytes. Split inside multibyte text too.
    return new Response(new ReadableStream({start(out) {
      for (let at=0; at<bytes.length; at+=37) {
        const part = bytes.subarray(at,at+37);
        const slab = new Uint8Array(part.length+8).fill(0x1e);
        slab.set(part,3); out.enqueue(slab.subarray(3,3+part.length));
      }
      out.close();
    }}), {headers:{'content-type':'application/json-seq'}});
  }});
  const seen=[]; journal.subscribePermissions(sid, settings=>seen.push(settings));
  assert.deepEqual(await Array.fromAsync(journal.read(sid,1)), [event]);
  assert.equal(seen.length,1);
});

test('a malformed byte window cancels an unfinished response without publishing permissions', async () => {
  let cancellations=0;
  const slab=Uint8Array.of(0,30,255,10,30,0);
  const body=new ReadableStream({
    start(controller) { controller.enqueue(slab.subarray(1,5)); },
    cancel() { cancellations++; },
  });
  const journal=new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'fixture',fetchImpl:async () =>
    new Response(body,{headers:{'content-type':'application/json-seq'}})});
  const seen=[]; journal.subscribePermissions(sid,settings=>seen.push(settings));
  await assert.rejects(journal.read(sid)[Symbol.asyncIterator]().next(),/journal_sequence_invalid/);
  assert.equal(cancellations,1); assert.equal(body.locked,false); assert.deepEqual(seen,[]);
});

test('a cold projection read preserves each original receipt and only admits a complete journal', async () => {
  const created = { ...event, sequence: 1, type: 'session.created', payload: {} };
  const message = { messageIndex: 0, contributionId: 'same-id', contributionKind: 'journalMessages', label: '历史🦉', role: 'user',
    blocks: [{ blockIndex: 0, kind: 'text' }], filesystemReferences: [{ itemId: 'file:1', label: 'a' }], extra: { future: [1, null] } };
  const receipt = (sequence, messages) => ({ ...event, sequence, type: 'context.composed', payload: { providerRequestId: 'r'+sequence, messages } });
  const second = structuredClone(message); second.extra.future[0] = { changed: true };
  const rows = [created, receipt(2,[message, message]), receipt(3,[message, second]),
    receipt(4,[{...message, blocks:[{blockIndex:0,kind:'reasoning'}]}, {...second, filesystemReferences:[]}])];
  let wire = rows.map(frame).join('')+frame({ count: rows.length, permissions });
  const journal = new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'fixture',fetchImpl:async () => sequence(wire,73)});
  const published=[]; journal.subscribePermissions(sid, value=>published.push(value));
  const original = wire;
  wire = rows.map(frame).join('')+frame({count:rows.length+1,permissions});
  await assert.rejects(readSessionEvents(journal, sid, true),/journal_sequence_invalid/); assert.deepEqual(published,[]);
  wire=original;
  assert.deepEqual(await readSessionEvents(journal,sid,true),rows);
  const ordinary = await readSessionEvents(journal,sid);
  ordinary[1].payload.messages[0].blocks[0].kind='changed by caller';
  assert.equal(ordinary[2].payload.messages[0].blocks[0].kind,'text','ordinary journal consumers own each decoded event');
  for (const [bad, message] of [[{...rows[1],sessionId:'session:other'},'session_event_identity_mismatch'],
    [{...rows[1],sequence:4},'session_event_sequence_gap']]) {
    wire=frame(created)+frame(bad)+frame({count:2,permissions});
    await assert.rejects(readSessionEvents(journal,sid,true),e=>e.message===message);
  }
  wire=frame({...event,sequence:1})+frame({count:1,permissions});
  await assert.rejects(readSessionEvents(journal,sid,true),/session_creation_event_missing/);
  wire=frame({count:0,permissions:{}});
  await assert.rejects(readSessionEvents(journal,sid,true),/session_not_found/);
});

test('legacy JSON responses, missing version capability and original journal errors remain usable', async () => {
  let reply;
  const journal = new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'secret',fetchImpl:async () => reply});
  reply=new Response('Not found',{status:404});
  assert.equal(await journal.historyVersion(),undefined);
  reply=Response.json({ok:true,data:{value:[event],permissions:{}}});
  assert.deepEqual(await Array.fromAsync(journal.read(sid)),[event]);
  reply=Response.json({ok:false,error:'session_event_corrupt',message:'original row diagnostic'});
  await assert.rejects(Array.fromAsync(journal.read(sid)),err => err.code==='session_event_corrupt' && err.message==='original row diagnostic');
});

test('archive owner preflight is a private non-deleting request and fails on an absent or invalid receipt', async () => {
  const members = [sid, 'session:child']; let reply;
  const journal = new HttpCommandJournal({ apiBase: 'http://fixture', serviceToken: 'private', fetchImpl: async (url, init) => {
    assert.equal(new URL(url).pathname, '/api/local-agent/journal/check-deletion');
    assert.equal(init.method, 'POST'); assert.equal(init.headers['x-achbit-session-service-token'], 'private');
    assert.deepEqual(JSON.parse(init.body), members); return reply;
  } });
  reply = Response.json({ ok: false, error: 'session_delete_active_run', message: 'original owner error' });
  await assert.rejects(journal.assertSessionsDeletable(members), e => e.code === 'session_delete_active_run' && e.message === 'original owner error');
  reply = Response.json({ ok: true });
  await assert.rejects(journal.assertSessionsDeletable(members), /session_delete_check_invalid/);
  reply = Response.json({ ok: true, data: true });
  await journal.assertSessionsDeletable(members);
});

test('a selected message publication requires its complete source revision before an observer receives permissions', async () => {
  let reply;
  const journal = new HttpCommandJournal({apiBase:'http://fixture',serviceToken:'fixture',fetchImpl:async () => reply});
  const seen=[];
  journal.subscribePermissions(sid,value=>seen.push(value));
  reply=sequence(frame(event)+frame({count:1,permissions}),551);
  await assert.rejects(journal.readMessageHistory(sid),/message_history_revision_missing/);
  assert.deepEqual(seen,[]);
  reply=sequence(frame(event)+frame({count:1,revision:20,permissions}),551);
  assert.deepEqual(await journal.readMessageHistory(sid),{revision:20,events:[event]});
  assert.equal(seen.length,1);
  reply=new Response('Not found',{status:404});
  assert.equal(await journal.readMessageHistory(sid),undefined);
});

for (const capability of [null, '1']) {
  test(`message reads respect private audiences across Host versions (audience header ${capability})`, async () => {
    const created = { ...event, type: 'session.created', sequence: 1, payload: { displayTitle: 'Fixture', workspaceBindings: [] } };
    const audience = { ...event, type: 'provider.turn.settled', runId: 'run:one', sequence: 2,
      payload: { providerRequestId: 'private', outputAudience: 'internal' } };
    const internal = { ...event, type: 'message.committed', sequence: 3, runId: 'run:one',
      payload: { role: 'assistant', providerRequestId: 'private', messageId: 'internal', content: 'Private' } };
    const progress = { ...event, type: 'message.committed', sequence: 4, runId: 'run:one',
      payload: { role: 'assistant', providerRequestId: 'public', messageId: 'progress', content: 'Public' } };
    const complete = [created, audience, internal, progress];
    let wholeReads = 0;
    const journal = new HttpCommandJournal({ apiBase: 'http://fixture', serviceToken: 'fixture', fetchImpl: async url => {
      const sparse = new URL(url).pathname.endsWith('/message-history');
      if (!sparse) wholeReads++;
      const events = sparse && !capability ? [created, internal, progress] : complete;
      const reply = sequence(events.map(frame).join('') + frame({ count: events.length, revision: 4, permissions }), 37);
      if (sparse && capability) reply.headers.set('x-achbit-message-audience', capability);
      return reply;
    } });
    const { readConversation } = await import('../dist/local-agent/conversationRead.js');
    const read = options => readConversation(journal, { sessionId: sid, view: 'messages', ...options });
    assert.deepEqual((await read({ limit: 1 })).items.map(item => item.messageId), ['progress']);
    assert.deepEqual((await read({ throughSequence: 3 })).items, []);
    await assert.rejects(read({ messageId: 'internal' }), /message_not_found/);
    assert.equal(wholeReads, capability ? 0 : 3);
  });
}
