import { createContext, useContext, useMemo, type ReactNode } from 'react';
import type { ActivityProjection, AgentTaskProjection, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button, DisclosureSummary, UiIcon } from '../../ui-components';

import { requestReader, type AgentReaderTarget } from './readerState';

type AgentSelection = { sessionId: string; entryId: string };
export function requestAgentConversation(parentSessionId: string, sessionId: string, entryId: string, returnToConversation = false): void {
  requestReader(parentSessionId, { kind: 'agent', parentSessionId, agentSessionId: sessionId, entryId, ...(returnToConversation ? {returnToConversation} : {}) });
}
export function requestAgentOverview(parentSessionId: string): void {
  requestReader(parentSessionId, { kind: 'agent', parentSessionId });
}
export const AgentNavigation = createContext({ selected: null as AgentSelection | null,
  activeAgent: null as AgentReaderTarget | null, closeAgent: () => {},
  messageTasks: new Map<string, string>(), tasks: [] as readonly AgentTaskProjection[], pendingDecisions: [] as NonNullable<SessionProjection['pendingAgentDecisions']>,
  open: (_selection: AgentSelection | null) => {} });

// Messages have no task ID on the wire. Match them only between the assignment's
// start and completion in the same parent run, including across disclosure breaks.
function matchMessageTasks(activities: readonly ActivityProjection[] | undefined) {
  const active = new Map<string, { taskId: string; runId: string }>();
  const messages = new Map<string, string>();
  const events = activities?.filter(item => item.agent).sort((a, b) => a.sequence - b.sequence) ?? [];
  for (const item of events) {
    const { agentSessionId, taskId, phase } = item.agent!;
    if (phase === 'started' && taskId) {
      active.set(agentSessionId, { taskId, runId: item.runId });
      continue;
    }
    const task = active.get(agentSessionId);
    if (!task || task.runId !== item.runId) continue;
    if (phase === 'updated') messages.set(item.activityId, task.taskId);
    else if (phase === 'completed' && task.taskId === taskId) active.delete(agentSessionId);
  }
  return messages;
}

/** Reader owns navigation state; switching this view never starts or stops an Agent. */
export function AgentNavigationScope({ children, sessionId, activeAgent, onCloseAgent, tasks = [], activities, pendingDecisions = [] }: {
  children: ReactNode; activities?: readonly ActivityProjection[]; tasks?: readonly AgentTaskProjection[];
  sessionId?: string | null; pendingDecisions?: SessionProjection['pendingAgentDecisions'];
  activeAgent?: AgentReaderTarget | null; onCloseAgent?(): void;
}) {
  const parent = useContext(AgentNavigation);
  const messageTasks = useMemo(() => matchMessageTasks(activities), [activities]);
  const active = activeAgent === undefined ? parent.activeAgent : activeAgent;
  const closeAgent = onCloseAgent ?? parent.closeAgent;
  const selected = active?.agentSessionId && active.parentSessionId === sessionId ? { sessionId: active.agentSessionId, entryId: active.entryId ?? '' } : null;
  const open = (selection: AgentSelection | null) => {
    if (!selection) closeAgent();
    else if (sessionId) requestAgentConversation(sessionId, selection.sessionId, selection.entryId);
  };
  return <AgentNavigation.Provider value={{ selected, open, activeAgent: active, closeAgent, tasks, messageTasks, pendingDecisions }}>{children}</AgentNavigation.Provider>;
}

export const useAgentNavigation = () => useContext(AgentNavigation);

/** A later task on the same Session cannot change an earlier task's displayed outcome. */
export function agentTaskNeedsInput(task: AgentTaskProjection | undefined, decisions: SessionProjection['pendingAgentDecisions']): boolean {
  return Boolean(task?.status === 'running' && task.childRunId
    && decisions?.some(decision => decision.agentSessionId === task.agentSessionId && decision.runId === task.childRunId));
}

type AgentActivity = ActivityProjection & { agent: NonNullable<ActivityProjection['agent']> };
const statusLabel = (language: UiLanguage, status: string) => t(language, status === 'needsInput' ? 'agent.team.needsInput'
  : status === 'history' ? 'agent.team.fold.history' : status === 'started' ? 'agent.team.fold.started' : `agent.team.status.${status}`);

/** Count Sessions, retain task outcomes, and keep every distinct journal activity in sequence. */
function useAgentEvents(activities: readonly ActivityProjection[]) {
  const navigation = useAgentNavigation();
  const tasks = new Map(navigation.tasks.map(task => [task.taskId, task]));
  const events = [...new Map(activities.filter((a): a is AgentActivity => !!a.agent).map(a => [a.activityId, a])).values()]
    .sort((a, b) => a.sequence - b.sequence);
  const members = new Map<string, Map<string, string>>();
  for (const a of events) {
    const { agentSessionId, phase } = a.agent;
    const taskId = a.agent.taskId ?? navigation.messageTasks.get(a.activityId);
    const outcomes = members.get(agentSessionId) ?? new Map<string, string>();
    members.set(agentSessionId, outcomes);
    if (taskId) {
      const candidate = tasks.get(taskId);
      const task = candidate?.agentSessionId === agentSessionId ? candidate : undefined;
      // A message's activity.status is 'completed' for its delivery, not the child's result.
      outcomes.set(taskId, phase === 'completed' ? a.status : agentTaskNeedsInput(task, navigation.pendingDecisions) ? 'needsInput' : task?.status ?? (phase === 'started' ? 'running' : 'history'));
    }
  }
  const statuses = new Set<string>();
  for (const outcomes of members.values()) {
    // A message carries no assignment identity. A different task on this Session
    // may have started after this activity was recorded.
    if (!outcomes.size) statuses.add('history');
    for (const status of outcomes.values()) statuses.add(status);
  }
  return { events, members: [...new Map(events.map(a => [a.agent.agentSessionId, a.label]))], statuses };
}

// The sender's successful control receipt has its own journal sequence and call ID.
function sentToChild(activity: ActivityProjection): boolean {
  return activity.agent?.phase === 'updated' && activity.status === 'completed' && Boolean(activity.callId)
    && activity.activityId === `agent:sent:${activity.sequence}`;
}

function AgentMark({ sessionId }: { sessionId: string }) {
  let hash = 0;
  for (const ch of sessionId) hash = (Math.imul(hash, 31) + ch.charCodeAt(0)) >>> 0;
  const glyphs = ['agent', 'appearance', 'subagents'] as const;
  return <span aria-hidden="true" className="agent-tasks__mark" data-tone={hash % 6}>
    <UiIcon name={glyphs[Math.floor(hash / 6) % glyphs.length]!} size={13} />
  </span>;
}

/** Each line opens the same child Reader; phase and targeting come from the event, never the display name. */
export function AgentGroupSummary({ activities, language }: { activities: readonly ActivityProjection[]; language: UiLanguage }) {
  const navigation = useAgentNavigation();
  const tasks = new Map(navigation.tasks.map(task => [task.taskId, task]));
  return <ol className="agent-tasks__event-list">{activities.map(a => {
    if (!a.agent) return null;
    const status = a.agent.phase === 'completed' ? a.status : a.agent.phase;
    const task = a.agent.taskId && tasks.get(a.agent.taskId);
    const error = a.agent.phase === 'completed' && task && task.agentSessionId === a.agent.agentSessionId ? task.result?.error : undefined;
    const label = statusLabel(language, status), entryId = a.activityId, sessionId = a.agent.agentSessionId;
    const selected = navigation.selected?.entryId === entryId && navigation.selected?.sessionId === sessionId;
    const sent = sentToChild(a);
    const action = sent ? t(language, 'agent.team.sentTo', { name: a.label }) : `${a.label} · ${label}`;
    return <li key={entryId}><Button variant="ghost" size="compact" aria-pressed={selected} aria-label={action}
      data-agent-session={sessionId} data-agent-entry={entryId}
      className={`agent-tasks__event agent-tasks__event--${status}`} onClick={() => navigation.open(selected ? null : { sessionId, entryId })}>
      {sent ? <UiIcon name="message" size={14} /> : <AgentMark sessionId={sessionId} />}
      <span className="agent-tasks__event-name">{sent ? action : a.label}{error && <small className="agent-tasks__event-error">{error.message}</small>}</span>
      {!sent && <small>{label}</small>}</Button></li>;
  })}</ol>;
}

export function AgentActivityDisclosure({ activities, language, expanded, onChange, summaryAction }: {
  activities: readonly ActivityProjection[]; language: UiLanguage; expanded: boolean; onChange(next: boolean, summary: HTMLElement): void;
  summaryAction?: Record<string, string>;
}) {
  const { members, statuses, events } = useAgentEvents(activities);
  const count = members.length;
  if (!count) return null;
  const active = ['needsInput', 'indeterminate', 'running'].find(status => statuses.has(status));
  const outcome = statuses.size === 1 && events.some(a => a.agent.phase === 'completed')
    ? [...statuses][0] : undefined;
  const status = active ?? outcome ?? (statuses.size === 1 && statuses.has('completed') ? 'completed' : 'history');
  const names = new Intl.ListFormat(language, { style: 'long', type: 'conjunction' }).format(members.map(([, name]) => name));
  const countLabel = t(language, count === 1 ? 'agent.team.fold.one' : 'agent.team.fold.many', { count });
  return <details className="agent-tasks__fold" open={expanded}>
    <DisclosureSummary {...summaryAction} aria-expanded={expanded} aria-label={`${countLabel} · ${names} · ${statusLabel(language, status)}`} data-conversation-disclosure={`agent-fold:${events[0]!.activityId}`} onClick={event => {
      event.preventDefault(); onChange(!expanded, event.currentTarget);
    }}><span className="agent-tasks__marks" aria-hidden="true">{members.slice(0, 3).map(([id]) => <AgentMark key={id} sessionId={id} />)}</span>
      <strong className="agent-tasks__names" title={names}>{names}</strong>
      <span className={`agent-tasks__fold-status agent-tasks__fold-status--${status}`}>{statusLabel(language, status)}</span>
    </DisclosureSummary>
    {expanded && <AgentGroupSummary activities={events} language={language} />}
  </details>;
}
