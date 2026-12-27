import type { ConversationCatalog, ConversationSessionStatus } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import type { PetBaseline } from './motion';

type Row = { id: string; label: string; heading?: string; cardTitle?: string };
type Groups = Map<string, ConversationCatalog['sessions']>;
export type PetActivity = { baseline: PetBaseline; sessions: Row[] };

const graphemes = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity: 'grapheme' }) : null;

const singleLine = (value: string) => value.replace(/[\s\0]+/gu, ' ').trim();

// Native menus size to the longest label. Budget roughly two Latin letters
// per CJK glyph, reserving room for the ellipsis only when it is needed.
function menuLabel(label: string, limit: number) {
  if (label.length * 2 <= limit) return label;
  let width = 0, cut = 0;
  for (const part of graphemes?.segment(label) ?? label) {
    const glyph = typeof part === 'string' ? part : part.segment;
    width += /^[ -~]$/u.test(glyph) ? 1 : 2;
    if (width > limit) return label.slice(0, cut).trimEnd() + '…';
    if (width <= limit - 2) cut += glyph.length;
  }
  return label;
}

function qualify(row: Row, suffix: string) {
  row.label += suffix;
  if (row.cardTitle) row.cardTitle += suffix;
}

function duplicateLabels(rows: Row[]) {
  const seen = new Set<string>(), repeated = new Set<string>();
  for (const { label } of rows) {
    if (seen.has(label)) repeated.add(label);
    seen.add(label);
  }
  return repeated;
}

// Only navigable conversations from the sidebar catalog belong in this menu.
// Use the same status revisions as the sidebar, including background sessions.
export function petActivity(catalog: ConversationCatalog | null, statuses: Readonly<Record<string, ConversationSessionStatus>>,
  language: UiLanguage): PetActivity {
  if (!catalog) return { baseline: 'rest', sessions: [] };
  const waiting: Groups = new Map(), working: Groups = new Map();
  for (const session of catalog.sessions) {
    const run = statuses[session.id]?.run;
    if (!run || !['waiting', 'running', 'releasing'].includes(run.status)) continue;
    const status = run.status === 'waiting' && run.waitingReason
      ? t(language, 'agent.activity.waiting.' + run.waitingReason)
      : t(language, 'agent.run.status.' + run.status);
    const groups = run.status === 'waiting' ? waiting : working;
    const group = groups.get(status);
    if (group) group.push(session);
    else groups.set(status, [session]);
  }

  const projects = new Map(catalog.projects.map(project => [project.id, project.title]));
  const sessions = [...waiting, ...working].flatMap(([heading, group], groupIndex) => {
    const rows: Row[] = group.map(({ id, title }, index) => {
      const text = singleLine(title);
      const row: Row = { id, label: menuLabel(text, 24) || t(language, 'agent.session.newTitle') };
      // Only the first session can be pinned. Its fixed-width card fits text using the native font.
      if (groupIndex === 0 && index === 0 && text) row.cardTitle = text;
      return row;
    });
    // Headings are not sessions: the badge count and navigation IDs stay unchanged.
    rows[0].heading = heading;
    const repeated = duplicateLabels(rows);
    if (!repeated.size) return rows;
    // Compare visible strings: longer titles and project names can share a prefix.
    rows.forEach((row, i) => {
      const projectId = group[i].projectId;
      if (!projectId || !repeated.has(row.label)) return;
      const project = menuLabel(singleLine(projects.get(projectId) ?? ''), 10);
      if (project) {
        row.label = menuLabel(row.label, 16);
        qualify(row, ' · ' + project);
      }
    });
    const ambiguous = duplicateLabels(rows);
    for (const row of rows) {
      if (ambiguous.has(row.label)) qualify(row, ' #' + row.id.slice(-6));
    }
    return rows;
  });
  return { baseline: waiting.size ? 'waiting' : working.size ? 'working' : 'rest', sessions };
}

// A streaming reply can advance the revision on every token without changing
// anything visible in the pet. Do not republish identical native menus.
export function sameActivity(a: PetActivity, b: PetActivity) {
  return a.baseline === b.baseline && a.sessions.length === b.sessions.length
    && a.sessions.every((row, i) => row.id === b.sessions[i].id && row.label === b.sessions[i].label
      && row.heading === b.sessions[i].heading && row.cardTitle === b.sessions[i].cardTitle);
}
