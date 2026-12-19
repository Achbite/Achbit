import type { AgentChildProjection, AgentTaskProjection, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { DisclosureSummary } from '../../ui-components';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { requestAgentConversation, requestAgentOverview } from './agentNavigation';

/** Task outcomes remain in the journal. A settled failure frees a reusable member. */
export function agentMemberStatus(task: AgentTaskProjection | undefined, child: AgentChildProjection | undefined, needsInput: boolean) {
  if (needsInput) return 'needsInput';
  if (task?.status === 'indeterminate') return 'indeterminate';
  if (child?.closed) return 'closed';
  if (task?.status === 'failed') return (child?.capabilities ?? task.capabilities)?.continuation ? 'idle' : 'ended';
  return task?.status ?? 'idle';
}

/** A display of the latest member facts; opening history reuses the conversation's navigation. */
export function agentOverviewMembers(projection: Pick<SessionProjection, 'sessionId' | 'agentTasks' | 'agentChildren' | 'pendingAgentDecisions'>) {
  const tasks = new Map(projection.agentTasks?.map(task => [task.agentSessionId, task]));
  const children = new Map(projection.agentChildren?.map(child => [child.agentSessionId, child]));
  const decisions = new Map(projection.pendingAgentDecisions?.map(decision => [decision.agentSessionId, decision]));
  const ids = new Set([...children.keys(), ...tasks.keys(), ...decisions.keys()]);
  return [...ids].map(sessionId => ({ sessionId,
    name: tasks.get(sessionId)?.displayName ?? children.get(sessionId)?.displayName ?? decisions.get(sessionId)!.displayName,
    status: agentMemberStatus(tasks.get(sessionId), children.get(sessionId), decisions.has(sessionId)),
    description: tasks.get(sessionId)?.result?.content ?? tasks.get(sessionId)?.text,
  }));
}

export const agentMemberStatusKey = (status: string) => status === 'closed' ? 'agent.team.closed' : status === 'needsInput' ? 'agent.team.needsInput' : `agent.team.status.${status}`;

export function AgentOverview({ projection, language }: { projection: Pick<SessionProjection, 'sessionId' | 'agentTasks' | 'agentChildren' | 'pendingAgentDecisions'>; language: UiLanguage }) {
  const members = agentOverviewMembers(projection);
  // Finished or closed members still have history; hide only a Session with no members.
  if (!members.length) return null;
  const counts = new Map<string, number>();
  for (const member of members) counts.set(member.status, (counts.get(member.status) ?? 0) + 1);
  const statuses = ['needsInput', 'running', 'indeterminate', 'idle', 'completed', 'ended', 'cancelled', 'closed']
    .filter(status => counts.has(status));
  const summary = statuses.map(status => `${counts.get(status)} ${t(language,
    status === 'completed' ? 'agent.team.summaryCompleted' : agentMemberStatusKey(status))}`).join(' · ');
  return <section className="achbit-gui-task-list-card">
    <details key={projection.sessionId} className="achbit-gui-agent-disclosure">
      <DisclosureSummary className="achbit-gui-task-list-card__title">{t(language, 'agent.team.title')}</DisclosureSummary>
      <div className="achbit-gui-agent-members">{members.map(member =>
        <button type="button" key={member.sessionId} className="achbit-gui-agent-member" data-history-member={member.sessionId}
          onClick={() => requestAgentConversation(projection.sessionId, member.sessionId, 'overview:' + member.sessionId, true)}>
          <AchbitShellIcon name="subagents"/><span>{member.name}</span><small>{t(language, agentMemberStatusKey(member.status))}</small>
          <AchbitShellIcon name="chevronRight"/>
        </button>)}</div>
    </details>
    <button type="button" className="achbit-gui-agent-summary" aria-label={t(language, 'agent.page.overview')}
      title={summary} onClick={() => requestAgentOverview(projection.sessionId)}>
      <AgentMarks count={members.length} />
      <span className="achbit-gui-agent-summary__counts">{summary}</span>
    </button>
  </section>;
}

function radialMark(count: number, petal: React.ReactElement) {
  return Array.from({ length: count }, (_, turn) =>
    <g key={turn} transform={`rotate(${turn * 360 / count} 8 8)`} opacity={turn % 2 ? .72 : 1}>{petal}</g>);
}

const agentMarks = [
  radialMark(5, <ellipse cx="8" cy="4.3" rx="2.2" ry="3.6" />),
  radialMark(8, <path d="M8 8 2.6 4.9 8 .6 10.3 3.5 8 2.8Z" />),
  radialMark(4, <path d="M8 8V4.3a3.3 3.3 0 1 1-3.3-3.3c2.5 0 2.5 3.7 0 3.7-.8 0-1.3-.6-1.3-1.3" fill="none" stroke="currentColor" strokeWidth="1.3"/>),
  <><path d="M.8 1h14.4L8 15Z" /><path opacity=".55" d="M1 15 5 7l4 8ZM7 15l4-8 4 8Z"/></>,
];

function AgentMarks({ count }: { count: number }) {
  return <span className="achbit-gui-agent-marks" aria-hidden="true">
    {agentMarks.slice(0, count).map((shape, index) =>
      <svg key={index} className="achbit-gui-agent-mark" viewBox="0 0 16 16" fill="currentColor">{shape}</svg>)}
  </span>;
}

/** Only parent projection facts are used; this list does not open every child's history. */
export function AgentOverviewList({ projection, language }: { projection: Pick<SessionProjection, 'sessionId' | 'agentTasks' | 'agentChildren' | 'pendingAgentDecisions'>; language: UiLanguage }) {
  const members = agentOverviewMembers(projection);
  if (!members.length) return <p className="agent-tasks__list-empty">{t(language, 'agent.page.empty')}</p>;
  return <div className="agent-tasks__overview">
    {['needsInput', 'running', 'idle', 'completed', 'ended', 'cancelled', 'indeterminate', 'closed'].map(status => {
      const group = members.filter(member => member.status === status);
      if (!group.length) return null;
      return <section key={status} aria-label={t(language, agentMemberStatusKey(status))}>
        <h3>{t(language, agentMemberStatusKey(status))}<span>{group.length}</span></h3>
        <div className="achbit-gui-agent-members">
          {group.map(member => <button type="button" key={member.sessionId} data-history-member={member.sessionId} className={`achbit-gui-agent-member achbit-gui-agent-member--${member.status}`}
            onClick={() => requestAgentConversation(projection.sessionId, member.sessionId, `overview:${member.sessionId}`)}>
            <AchbitShellIcon name="subagents" /><span><strong>{member.name}</strong>
              {member.description && <small>{member.description}</small>}</span><AchbitShellIcon name="chevronRight" />
          </button>)}
        </div>
      </section>;
    })}
  </div>;
}
