import type { DirectChatHistory, DirectChatSession, DirectChatTurn } from '../../src/services/directChat';

/** The workbench has no native model or Session. Only this HTTP route supplies direct chats. */
export function directChatFixture(english: boolean) {
  const stamp = '2026-01-01T00:00:00Z';
  const catalog = {
    sessions: [],
    projects: [english ? 'Field notes' : '调研笔记', english ? 'Archive' : '资料归档'].map((title, index) => ({
      id: 'project-' + index, title, createdAt: stamp, updatedAt: stamp,
      workspaceBindings: index ? [] : [{ workspaceId: 'workspace-0', displayName: 'notes' }],
    })),
  };
  const session: DirectChatSession = {
    projectId: 'project-0', sessionId: 'direct-existing', title: english ? 'Check a draft' : '校对草稿',
    registrationId: 'echo', name: 'Echo', registrationRevision: 2, memberId: 'member-a', detached: false,
  };
  const sessions = [session];
  const sample: DirectChatTurn = {
    turnId: 'turn-2', requestId: 'request-2', status: 'completed', released: true, error: null,
    text: english ? 'Is the schedule clear?' : '这个时间安排清楚吗？',
    answer: english ? 'Yes. **Tuesday** is the review date.' : '清楚，**周二**安排评审。',
  };
  const earlier = { ...sample, turnId: 'turn-1', requestId: 'request-1', text: english ? 'Earlier draft' : '上次的草稿',
    answer: english ? 'I have read the first draft.' : '我已读过初稿。' };
  const turns = new Map<string, DirectChatTurn[]>([[session.sessionId, [sample]]]);
  const calls: Record<string, unknown>[] = [];
  let reject = false;
  const ok = (data: unknown) => Response.json({ ok: true, data });
  return {
    get catalog() { return session.detached ? { ...catalog, projects: [] } : catalog; },
    detach() { for (const item of sessions) item.detached = true; },
    calls, rejectNextSend() { reject = true; },
    handle(input: Record<string, string> | { action: 'direct.read'; detached: true }) {
      calls.push(input);
      if ('detached' in input) {
        if (input.action !== 'direct.read' || input.detached !== true || Object.keys(input).length !== 2) {
          throw Error('Invalid detached chat request');
        }
        return ok({ sessions: sessions.filter(item => item.detached) });
      }
      const { action, sessionId, projectId, registrationId, requestId, turnId, beforeTurnId, text } = input;
      if (action === 'registry.list') return ok({ registrations: [
        { id: 'hidden', name: 'Ineligible' },
        { id: 'echo', name: 'Echo', directChatAvailable: true },
        { id: 'notes', name: 'Notes', directChatAvailable: true },
      ] });
      if (action === 'direct.read' && projectId) return ok({ sessions: sessions.filter(s => !s.detached && s.projectId === projectId) });
      if (session.detached && (action === 'direct.create' || action === 'direct.send')) throw Error('This project was removed');
      if (action === 'direct.create' && projectId === session.projectId && input.nativeSandbox === 'none') {
        const name = registrationId === 'echo' ? 'Echo' : 'Notes';
        const item = { ...session, name, title: input.title ?? name, sessionId: 'direct-new-' + sessions.length,
          registrationId, memberId: 'member-' + sessions.length };
        sessions.unshift(item);
        turns.set(item.sessionId, []);
        return ok(item);
      }
      const target = sessions.find(item => item.sessionId === sessionId);
      const records = turns.get(sessionId);
      if (!target || !records) throw Error('Unexpected direct chat target');
      const last = records.at(-1);
      if (action === 'direct.read') {
        if (beforeTurnId && beforeTurnId !== sample.turnId) throw Error('Unexpected cursor');
        const history: DirectChatHistory = { ...target, turns: beforeTurnId ? [earlier] : records,
          hasEarlier: target === session && !beforeTurnId };
        const result = ok(history);
        if (last?.status === 'stopping') Object.assign(last, { status: 'cancelled', error: 'external_agent_cancelled', released: true });
        return result;
      }
      if (action === 'direct.send') {
        if (reject) { reject = false; throw Error('fixture_send_rejected'); }
        const next = 'sent-' + records.length;
        records.push({ turnId: next, text, requestId, status: 'running', released: null, answer: null, error: null });
        return ok({ sessionId, turnId: next, status: 'running' });
      }
      if (action === 'direct.stop' && last && last.turnId === turnId && last.status === 'running') {
        last.status = 'stopping';
        return ok({ sessionId, turnId, status: last.status });
      }
      throw Error('Unexpected direct chat action');
    },
  };
}
