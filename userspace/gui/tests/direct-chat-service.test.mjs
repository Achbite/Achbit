import assert from 'node:assert/strict';
import test from 'node:test';
import { installGuiFetch, loadGuiModule, okFixture } from './gui-projection-contract.mjs';

const service = '/src/services/directChat.ts';
const session = {
  sessionId: 'direct-1', projectId: 'project-1', registrationId: 'echo', registrationRevision: 2,
  memberId: 'member-1', name: 'Echo', title: 'Review', detached: false,
};
const { sessionId, projectId, registrationId } = session;
const create = { projectId, registrationId, requestId: 'create-1', nativeSandbox: 'none', title: session.title };
const send = { sessionId, requestId: 'send-1', text: '  Agent: 只分析，不修改\n\n  tail  \n' };
const stop = { sessionId, turnId: 'turn-1', requestId: 'stop-1' };
const receipt = { sessionId, turnId: stop.turnId, status: 'running' };
const turn = {
  turnId: stop.turnId, requestId: send.requestId, text: send.text,
  status: 'cancelled', answer: null, error: 'external_agent_cancelled', released: true,
};
const page = { ...session, hasEarlier: true, turns: [turn] };

test('deleted project histories use an independent read and only stop the original turn', async t => {
  const { directChat } = await loadGuiModule(t, service);
  const detached = { ...session, detached: true };
  const history = { ...page, detached: true };
  const replies = [{ sessions: [detached] }, history, { ...receipt, status: 'stopping' }];
  const requests = [];
  installGuiFetch(t, (_, init) => {
    requests.push(JSON.parse(init.body));
    return okFixture(replies.shift());
  });
  assert.deepEqual(await directChat.detached(), [detached]);
  assert.deepEqual(await directChat.read(sessionId), history);
  assert.equal((await directChat.stop(stop)).status, 'stopping');
  assert.deepEqual(requests, [
    { action: 'direct.read', detached: true }, { action: 'direct.read', sessionId }, { action: 'direct.stop', ...stop },
  ]);
});

test('project and detached chat lists cannot cross or lose their access mode', async t => {
  const { directChat } = await loadGuiModule(t, service);
  let reply;
  installGuiFetch(t, () => okFixture(reply));
  for (const detached of [true, undefined, 'false']) {
    reply = { sessions: [{ ...session, detached }] };
    await assert.rejects(directChat.list(projectId), /direct_chat_list_invalid/);
  }
  reply = { sessions: [session] };
  await assert.rejects(directChat.detached(), /direct_chat_list_invalid/);
  for (const detached of [undefined, 'true']) {
    reply = { ...page, detached };
    await assert.rejects(directChat.read(sessionId), /direct_chat_history_invalid/);
  }
});

test('direct chat uses only the user collaboration route, retaining input, request IDs and page boundaries', async t => {
  const { directChat } = await loadGuiModule(t, service);
  const { signal } = new AbortController();
  const earlier = { ...session, hasEarlier: false, turns: [
    { ...turn, turnId: 'old-1', requestId: 'old-1', status: 'completed', answer: '  OK\n', error: null },
    { ...turn, turnId: 'old-2', requestId: 'old-2', status: 'failed', error: 'cleanup', released: false },
    { ...turn, turnId: 'old-3', requestId: 'old-3', status: 'unknown', error: null, released: null },
  ] };
  const stopping = { ...receipt, status: 'stopping' };
  const replies = [session, { sessions: [session] }, receipt, receipt, stopping, page, earlier];
  const requests = [];
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/collaboration');
    assert.equal(init.method, 'POST');
    assert.equal(init.signal, signal);
    assert.equal(init.headers['Content-Type'], 'application/json');
    requests.push(JSON.parse(init.body));
    return okFixture(replies.shift());
  });
  assert.deepEqual(await directChat.create(create, signal), session);
  assert.deepEqual(await directChat.list(projectId, signal), [session]);
  assert.deepEqual(await directChat.send(send, signal), receipt);
  assert.deepEqual(await directChat.send(send, signal), receipt);
  assert.deepEqual(await directChat.stop(stop, signal), stopping);
  assert.deepEqual(await directChat.read(sessionId, signal), page);
  assert.deepEqual(await directChat.read(sessionId, signal, turn.turnId), earlier);
  assert.deepEqual(requests, [
    { action: 'direct.create', ...create },
    { action: 'direct.read', projectId },
    { action: 'direct.send', ...send },
    { action: 'direct.send', ...send },
    { action: 'direct.stop', ...stop },
    { action: 'direct.read', sessionId },
    { action: 'direct.read', sessionId, beforeTurnId: turn.turnId },
  ]);
});

test('direct commands reject absent consent, forged actions, author fields and empty input before transport', async t => {
  const { directChat } = await loadGuiModule(t, service);
  let sent = 0;
  installGuiFetch(t, () => { sent++; return okFixture(session); });
  for (const override of [
    { nativeSandbox: undefined }, { nativeSandbox: 'managed' }, { action: 'registry.save' },
    { requestId: '' }, { title: '   ' }, { networkAccess: true },
  ]) await assert.rejects(directChat.create({ ...create, ...override }), /direct_chat/);
  for (const override of [{ author: 'agent' }, { action: 'direct.stop' }, { text: ' \n' }, { sessionId: '' }]) {
    await assert.rejects(directChat.send({ ...send, ...override }), /direct_chat/);
  }
  await assert.rejects(directChat.stop({ ...stop, turnId: ' ' }), /direct_chat/);
  await assert.rejects(directChat.stop({ ...stop, requestId: '' }), /direct_chat/);
  await assert.rejects(directChat.list(''), /direct_chat/);
  await assert.rejects(directChat.read(sessionId, undefined, ''), /direct_chat/);
  assert.equal(sent, 0);
});

test('direct chat rejects crossed identities, malformed history and a repeated cursor', async t => {
  const { directChat } = await loadGuiModule(t, service);
  let reply;
  installGuiFetch(t, () => okFixture(reply));
  reply = { sessions: [session, { ...session, projectId: 'other' }] };
  await assert.rejects(directChat.list(projectId), /direct_chat/);
  reply = { ...session, registrationId: 'other' };
  await assert.rejects(directChat.create(create), /direct_chat/);
  reply = { ...receipt, sessionId: 'other' };
  await assert.rejects(directChat.send(send), /direct_chat/);
  reply = { ...receipt, turnId: 'other' };
  await assert.rejects(directChat.stop(stop), /direct_chat/);
  for (const override of [
    { sessionId: 'other' }, { turns: [turn, turn] }, { turns: [{ ...turn, status: 'success' }] },
    { turns: [{ ...turn, released: 'false' }] }, { hasEarlier: 'false' },
  ]) {
    reply = { ...page, ...override };
    await assert.rejects(directChat.read(sessionId), /direct_chat/);
  }
  reply = page;
  await assert.rejects(directChat.read(sessionId, undefined, turn.turnId), /direct_chat/);
});

test('a rejected direct input retains the Host error without replay or fallback', async t => {
  const { directChat } = await loadGuiModule(t, service);
  const requests = [];
  installGuiFetch(t, (_, init) => {
    requests.push(JSON.parse(init.body));
    return Response.json({ ok: false, error: 'collaboration_command_rejected', message: 'Registration changed' });
  });
  await assert.rejects(directChat.send(send), { code: 'collaboration_command_rejected', message: /Registration changed/ });
  assert.deepEqual(requests, [{ action: 'direct.send', ...send }]);
});

test('only the explicit Host capability enables a registered program for direct chat', async t => {
  const { isDirectChatRegistration } = await loadGuiModule(t, service);
  const { collaboration } = await loadGuiModule(t, '/src/services/collaboration.ts');
  const registration = {
    kind: 'custom', enabled: true, networkAccess: false, transport: 'oneshot-stdio', launchMode: 'managed',
    instanceId: 'instance', name: 'Echo', executable: '/bin/cat', revision: 2, model: '', effort: '',
    probe: { status: 'verified', revision: 2, details: { available: true, protocol: 'oneshot-stdio', executable: '/bin/cat' } },
  };
  installGuiFetch(t, (url, init) => {
    assert.equal(url.pathname, '/api/conversation/collaboration');
    assert.deepEqual(JSON.parse(init.body), { action: 'registry.list' });
    return okFixture({ registrations: [
      { ...registration, id: 'older-host' },
      { ...registration, id: 'unsupported', directChatAvailable: false },
      { ...registration, id: 'malformed', directChatAvailable: 'true' },
      { ...registration, id: 'eligible', directChatAvailable: true },
    ] });
  });
  const { registrations } = await collaboration.registrations();
  assert.deepEqual(registrations.filter(isDirectChatRegistration).map(entry => entry.id), ['eligible']);
});
