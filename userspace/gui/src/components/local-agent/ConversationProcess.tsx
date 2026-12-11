import { Fragment, useState, type ReactNode } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { RunTiming } from './RunTiming';

export function ConversationProcessToggle({ sessionId, roundKey, language, expanded, elapsedMs, sequence, onToggle }: {
  sessionId: string; roundKey: string; language: UiLanguage; expanded: boolean; elapsedMs?: number;
  sequence?: number; onToggle(node: HTMLElement): void;
}) {
  const identity = useUiOwner('conversation.round', undefined, { sessionId, roundKey });
  return <div className="conversation-process-heading"><button {...identity.action('toggle-process','click')}
    className="conversation-process-toggle" type="button" data-conversation-anchor={roundKey + ':disclosure'}
    data-transcript-sequence={sequence} aria-expanded={expanded} onClick={event => onToggle(event.currentTarget)}>
    <AchbitShellIcon name="tool"/><span>{t(language, expanded ? 'agent.process.expanded' : 'agent.process.open')}</span>
    <AchbitShellIcon name="chevronDown" className="conversation-disclosure-chevron"/>
  </button><RunTiming timing={{responseElapsedMs: elapsedMs}} language={language}/></div>;
}

interface Process { id: string; elapsedMs?: number }

/** Keep task boundaries, user input and the final reply in their original reading order. */
export function ReaderProcessRows<T extends {key: string}>({ rows, processFor, renderRow, sessionId, language }: {
  rows: readonly T[]; processFor(row: T): Process | undefined; renderRow(row: T): ReactNode;
  sessionId: string; language: UiLanguage;
}) {
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  const seen = new Set<string>();
  return <>{rows.map(row => {
    const process = processFor(row);
    if (!process) return renderRow(row);
    const first = !seen.has(process.id);
    seen.add(process.id);
    const expanded = open.has(process.id);
    return <Fragment key={row.key}>
      {first && <ConversationProcessToggle sessionId={sessionId} roundKey={process.id} language={language}
        elapsedMs={process.elapsedMs} expanded={expanded} onToggle={() => setOpen(previous => {
          const next = new Set(previous);
          if (next.has(process.id)) next.delete(process.id); else next.add(process.id);
          return next;
        })}/>}
      {expanded && renderRow(row)}
    </Fragment>;
  })}</>;
}
