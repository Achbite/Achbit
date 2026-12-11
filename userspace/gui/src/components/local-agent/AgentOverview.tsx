import type { AgentChildProjection, AgentTaskProjection, SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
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
  const otherCounts = ['needsInput', 'running', 'ended', 'indeterminate', 'cancelled', 'closed', 'idle'].filter(status => counts.has(status));
  return <section className="achbit-gui-task-list-card">
    <div className="achbit-gui-task-list-card__title">{t(language, 'agent.team.title')}</div>
    <button type="button" className="achbit-gui-agent-summary" aria-label={t(language, 'agent.page.overview')}
      onClick={() => requestAgentOverview(projection.sessionId)}>
      <AchbitShellIcon name="subagents" />
      <span className="achbit-gui-agent-summary__active">{otherCounts.map(status => <span key={status}>
        {counts.get(status)} {t(language, agentMemberStatusKey(status))}
      </span>)}</span>
      {counts.has('completed') && <span>{counts.get('completed')} {t(language, agentMemberStatusKey('completed'))}</span>}
      <AchbitShellIcon name="chevronRight" />
    </button>
    <div className="achbit-gui-agent-members">{members.map(member =>
      <button type="button" key={member.sessionId} className="achbit-gui-agent-member" data-history-member={member.sessionId}
        onClick={() => requestAgentConversation(projection.sessionId, member.sessionId, 'overview:' + member.sessionId, true)}>
        <AchbitShellIcon name="subagents"/><span>{member.name}</span><small>{t(language, agentMemberStatusKey(member.status))}</small>
        <AchbitShellIcon name="chevronRight"/>
      </button>)}</div>
  </section>;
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
