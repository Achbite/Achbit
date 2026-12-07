import { useCallback, useEffect, useState } from 'react';
import type { CollaborationAttempt, CollaborationEvent, CollaborationSnapshot, CollaborationSupervision, CollaborationTask, ConversationSessionStatus, SessionProjection } from '@achbit/protocol';
import { watchProject } from '../../services/collaboration';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { t, type UiLanguage } from '../../i18n';

export function effectiveAttemptModel(attempt: CollaborationAttempt) {
  const source = attempt.historySource;
  return (source?.kind === 'official' && source.model) || attempt.registration.model;
}

export function projectText(language: UiLanguage) {
  return (key: string, values?: Record<string, string | number>) => t(language, 'collaboration.' + key, values);
}

/** A loaded catalog row is authoritative even when the user selected Independent chats. */
export function collaborationRoute(sessionId:string, session:{projectId?:string}|undefined, pendingProjectId?:string|null,
  visibleProjects?: ReadonlyArray<{id:string}>) {
  if (session) return session.projectId ?? sessionId;
  return pendingProjectId && (!visibleProjects || visibleProjects.some(row=>row.id===pendingProjectId)) ? pendingProjectId : sessionId;
}

export function useProjectId() {
  return useLocalAgentStore(state => state.sessionId
    ? collaborationRoute(state.sessionId,state.catalog.sessions.find(session => session.id === state.sessionId),state.preparedFromProjectId,
      state.catalogStatus==='ready' ? state.catalog.projects : undefined)
    : state.draftProjectId ?? (state.draftCollaborationRole==='planner' ? state.independentDraftSessionId : null));
}

export function roleView(projection: SessionProjection | null, draftRole: 'planner' | 'standard') {
  const selected = projection?.mode === 'minimal' ? 'standard' : projection?.collaborationRole ?? (projection ? 'standard' : draftRole);
  const active = Boolean(projection?.run && ['running', 'waiting', 'releasing', 'releaseFailed'].includes(projection.run.status));
  const current = active && projection?.run
    ? (projection.run.mode === 'minimal' ? 'standard' : projection.run.collaborationRole ?? 'standard') : selected;
  return { selected, current, pending: active && selected !== current };
}

export function usesProjectQuestionCards(projection: SessionProjection | null) {
  return Boolean(projection && !projection.agentContext && roleView(projection,'standard').current==='planner');
}

export function useCollaborationMode() {
  const projectId = useProjectId();
  const sessionId = useLocalAgentStore(state => state.sessionId);
  const projection = useLocalAgentStore(state => state.projection);
  const draftRole = useLocalAgentStore(state => state.draftCollaborationRole);
  const role = roleView(projection, draftRole);
  const child = Boolean(projection?.agentContext);
  const collaborationProjectId = !child && (role.selected === 'planner' || role.current === 'planner') ? projectId : null;
  return { ...role, sessionId, projectId, child, collaborationProjectId };
}

export function useProject(projectId: string | null, active: boolean, scopeSessionId: string | null, activate = true) {
  const initializeTeam = useLocalAgentStore(state => activate && state.sessionId === scopeSessionId
    && !!state.projection && !state.projection.agentContext
    && roleView(state.projection, state.draftCollaborationRole).current === 'planner');
  const [revision, setRevision] = useState(0);
  const [snapshot, setSnapshot] = useState<CollaborationSnapshot | null>(null);
  const [error, setError] = useState<{ projectId: string; scopeSessionId: string; message: string } | null>(null);
  const refresh = useCallback(() => setRevision(value => value + 1), []);
  useEffect(() => {
    if (!projectId || !scopeSessionId || !active) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let retryDelay = 1000;
    const connect = () => void watchProject(projectId, controller.signal, value => {
      retryDelay = 1000; setError(null); setSnapshot(value);
    }, scopeSessionId, initializeTeam).catch(cause => {
      if (controller.signal.aborted) return;
      setError({ projectId, scopeSessionId, message: String(cause.message ?? cause) });
      if (cause.status === 401 || cause.status === 403 || cause.code === 'collaboration_command_rejected') {
        setSnapshot(null);
        return;
      }
      timer = setTimeout(connect, retryDelay);
      retryDelay = Math.min(30000, retryDelay * 2);
    });
    setError(null); connect();
    return () => { clearTimeout(timer); controller.abort(); };
  }, [projectId, scopeSessionId, active, initializeTeam, revision]);
  return { snapshot: snapshot?.projectId === projectId && snapshot.scopeSessionId === scopeSessionId ? snapshot : null, error: error?.projectId === projectId && error.scopeSessionId === scopeSessionId ? error.message : null, refresh };
}

export function supervisionStage(supervision: CollaborationSupervision, assignedTask?: CollaborationTask) {
  if (supervision.status === 'human') return 'human';
  if (!assignedTask) return supervision.inspectedBy ? 'inspected' : supervision.triageTaskId ? 'assigned' : 'notified';
  return assignedTask.status;
}

export function projectAttention(snapshot: CollaborationSnapshot) {
  const byId = new Map(snapshot.tasks.map(task => [task.id, task]));
  const incidents = snapshot.tasks.flatMap(task => task.attempts.flatMap(attempt => {
    const s = attempt.supervision;
    if (!s) return [];
    const stage = supervisionStage(s, s.triageTaskId ? byId.get(s.triageTaskId) : undefined);
    const completed = stage === 'succeeded' || stage === 'failed' || stage === 'cancelled';
    const activeTriage = stage === 'running' || stage === 'queued' || stage === 'waiting';
    if (completed || (!activeTriage && attempt !== task.attempts.at(-1))) return [];
    return [{ task, attempt, supervision: s, stage }];
  }));
  const current = snapshot.tasks.flatMap(task => {
    const attempt = task.attempts.at(-1);
    return attempt ? [{ task, attempt }] : [];
  });
  return {
    incidents,
    reviews: current.filter(({ attempt }) => attempt.review?.status === 'pending'),
    waiting: current.filter(({ attempt }) => attempt.status === 'waiting'),
    memberWaits: snapshot.waiting ?? [],
  };
}


export function taskHeading(title: string) {
  const line = title.trim().split(/\r?\n/, 1)[0];
  const subject = line.replace(/^(?:【[^】]*】\s*)?(?:主题|Subject)\s*[:：]\s*/i, '');
  return subject.split(/。|[.!?]\s+/, 1)[0] || line;
}

export function waitReference(snapshot: CollaborationSnapshot, events: CollaborationEvent[], id: string) {
  const task = snapshot.tasks.find(task => task.id === id || task.attempts.some(attempt => attempt.id === id));
  if (task) return { title: taskHeading(task.title), recipients: [task.memberId] };
  const message = events.find(event => event.type === 'message.sent' && event.payload.messageId === id)?.payload;
  if (!message) return undefined;
  const recipients = Array.isArray(message.to) ? message.to.filter((to): to is string => typeof to === 'string') : [];
  return { title: typeof message.text === 'string' ? taskHeading(message.text) : '', recipients };
}

export function memberActivity(enabled: boolean, waitingForReply: boolean, run: ConversationSessionStatus['run'] | undefined,
  work: readonly CollaborationTask[]) {
  if (!enabled) return { kind: 'project', status: 'disabled' } as const;
  if (waitingForReply) return { kind: 'project', status: 'waiting' } as const;
  if (run && ['running', 'waiting', 'releasing', 'releaseFailed', 'indeterminate'].includes(run.status))
    return { kind: 'session', run } as const;
  const status = (['running', 'waiting', 'queued'] as const).find(state => work.some(task => task.status === state)) ?? 'idle';
  return { kind: 'project', status } as const;
}
