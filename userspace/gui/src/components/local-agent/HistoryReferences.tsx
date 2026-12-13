import { useId, useRef, useState } from 'react';
import type { ActivityProjection, ToolActivityProjection } from '@achbit/protocol';
import { openConversationMessage } from '../../achbit-gui/openConversationMessage';
import { t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { Button, ContextMenu, UiIcon } from '../../ui-components';
import './historyReferences.css';

type Reference = NonNullable<ToolActivityProjection['historyReference']>;
export function historyByRun(activities: readonly ActivityProjection[]) {
  const runs = new Map<string, Map<string, Reference>>();
  for (const { runId, tool, status } of activities) {
    if (status !== 'completed' || !tool?.historyReference) continue;
    const ref = tool.historyReference;
    const bySource = runs.get(runId) ?? new Map<string, Reference>();
    // Consecutive pages, tools and failure views of one chat share a link.
    if (!bySource.get(ref.sessionId)?.messageId) bySource.set(ref.sessionId, ref);
    runs.set(runId, bySource);
  }
  return runs;
}

export function HistoryReferences({ sources, language }: {
  sources: ReadonlyMap<string, Reference>; language: UiLanguage;
}) {
  const sessions = useLocalAgentStore(state => state.catalog.sessions);
  const [point, setPoint] = useState<{x: number; y: number}>();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useId();
  const label = t(language, 'agent.message.historyCount', {count: sources.size});
  const close = () => setPoint(undefined);
  return <>
    <Button size="compact" ref={trigger} aria-haspopup="menu" aria-expanded={!!point} aria-controls={point ? menu : undefined}
      title={label} aria-label={label} className="conversation-history-references" onClick={event => {
        const {left, bottom} = event.currentTarget.getBoundingClientRect();
        setPoint(point ? undefined : {x: left, y: bottom + 4});
      }}>
      <UiIcon name="message" /><span>{sources.size}</span>
    </Button>
    {point && <ContextMenu {...point} id={menu} anchor={trigger} label={label}
      className="achbit-gui-session-context-menu conversation-history-menu"
      onClose={reason => { close(); if (reason === 'escape') trigger.current?.focus({preventScroll:true}); }}>
      <div className="achbit-gui-session-context-menu__title">{label}</div>
      {[...sources.values()].map(({sessionId, messageId}) => {
        const session = sessions.find(row => row.id === sessionId);
        return <Button role="menuitem" key={sessionId} disabled={!session} title={session?.title}
          onClick={() => { close(); openConversationMessage(sessionId, messageId); }}>
          <UiIcon name="message" className="achbit-gui-menu-icon" />
          <span>{session?.title || t(language, 'agent.message.historyMissing')}</span>
        </Button>;
      })}
    </ContextMenu>}
  </>;
}
