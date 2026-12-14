import type { ConversationCatalog, ConversationSessionStatus } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import type { PetBaseline } from './motion';

type Row = { id: string; label: string };
export type PetActivity = { baseline: PetBaseline; sessions: Row[] };

function line(value: string, limit: number) {
  const label = value.replace(/[\s\0]+/gu, ' ').trim();
  const chars = Array.from(label);
  return chars.length <= limit ? label : chars.slice(0, limit - 1).join('') + '…';
}

// Only navigable conversations from the sidebar catalog belong in this menu.
// Use the same status revisions as the sidebar, including background sessions.
export function petActivity(catalog: ConversationCatalog | null, statuses: Readonly<Record<string, ConversationSessionStatus>>,
  language: UiLanguage): PetActivity {
  const waiting: Row[] = [], working: Row[] = [];
  if (!catalog) return { baseline: 'rest', sessions: [] };
  const projects = new Map(catalog.projects.map(project => [project.id, project.title]));
  const labels = new Map<string, number>();
  for (const session of catalog.sessions) {
    const run = statuses[session.id]?.run;
    if (!run || !['waiting', 'running', 'releasing'].includes(run.status)) continue;
    const status = run.status === 'waiting' && run.waitingReason
      ? t(language, 'agent.activity.waiting.' + run.waitingReason)
      : t(language, 'agent.run.status.' + run.status);
    const title = line(session.title, 42) || t(language, 'agent.session.newTitle');
    const project = session.projectId && projects.get(session.projectId);
    const label = status + '    ' + title + (project ? '   ·   ' + line(project, 22) : '');
    labels.set(label, (labels.get(label) ?? 0) + 1);
    (run.status === 'waiting' ? waiting : working).push({ id: session.id, label });
  }
  const sessions = waiting.concat(working);
  for (const row of sessions) {
    if (labels.get(row.label)! > 1) row.label += '   #' + row.id.slice(-6);
  }
  return { baseline: waiting.length ? 'waiting' : working.length ? 'working' : 'rest', sessions };
}

// A streaming reply can advance the revision on every token without changing
// anything visible in the pet. Do not republish identical native menus.
export function sameActivity(a: PetActivity, b: PetActivity) {
  return a.baseline === b.baseline && a.sessions.length === b.sessions.length
    && a.sessions.every((row, i) => row.id === b.sessions[i].id && row.label === b.sessions[i].label);
}
