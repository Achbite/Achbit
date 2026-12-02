import type { SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../i18n';
import type { UiEventInput } from './uiEvents';

type NoticeProjection = Pick<SessionProjection, 'sessionId' | 'revision' | 'activities'>;

/** Follow the journal only while this view is observing it. Navigation and lost
 * observation start a new baseline so opening history cannot emit old warnings. */
export class AgentFailureNotices {
  private sessionId?: string;
  private revision = 0;

  reset(): void { this.sessionId = undefined; }

  observe(projection: NoticeProjection, language: UiLanguage): UiEventInput[] {
    const previous = this.sessionId === projection.sessionId ? this.revision : undefined;
    if (previous !== undefined && projection.revision <= previous) return [];
    this.sessionId = projection.sessionId;
    this.revision = projection.revision;
    if (previous === undefined) return [];
    return projection.activities.flatMap(activity => {
      const agent = activity.agent;
      if (activity.sequence <= previous || activity.status !== 'failed'
        || agent?.phase !== 'completed' || !agent.taskId) return [];
      return [{ key: `agent-failure:${agent.taskId}:${activity.sequence}`, sessionId: projection.sessionId,
        tone: 'warning', text: t(language, 'agent.team.taskFailed', { name: activity.label }) }];
    });
  }
}
