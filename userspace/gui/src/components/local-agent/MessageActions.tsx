import { useState, type ReactNode } from 'react';
import { IconButton } from '../../ui-components';
import { openConversationMessage } from '../../achbit-gui/openConversationMessage';
import type { MessageFeedback, ProjectionMessage } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

const messageFormatters = new Map<UiLanguage, { time: Intl.DateTimeFormat; title: Intl.DateTimeFormat }>();

function messageTime(language: UiLanguage) {
  const cached = messageFormatters.get(language);
  if (cached) return cached;
  const formatters = {
    time: new Intl.DateTimeFormat(language, { hour: 'numeric', minute: '2-digit', hourCycle: 'h23' }),
    title: new Intl.DateTimeFormat(language, {
      year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric',
    }),
  };
  messageFormatters.set(language, formatters);
  return formatters;
}

/** Shared message chrome; clipboard and Session commands stay with their owner. */
export function MessageActions({ sessionId, message, language, copied, busy, canEdit, onCopy, onFeedback, onEdit, onBranch, history }: {
  sessionId?: string;
  message: ProjectionMessage;
  history?: ReactNode;
  language: UiLanguage;
  copied: boolean;
  busy: boolean;
  canEdit: boolean;
  onCopy(): void;
  onFeedback(feedback: MessageFeedback | null): void;
  onEdit(): void;
  onBranch?(messageId: string): Promise<void>;
}) {
  const [branching, setBranching] = useState(false);
  const origin = message.branchOrigin;
  const identity = useUiOwner('conversation.message-actions', undefined, {
    sessionId, messageId: message.messageId,
  });
  const copyLabel = t(language, copied ? 'agent.message.copied'
    : message.role === 'user' ? 'agent.message.copyMessage' : 'agent.message.copyResponse');
  const createdAt = new Date(/^\d+$/.test(message.createdAt) ? Number(message.createdAt) : message.createdAt);
  // Display the journal's message time; never substitute render time for missing data.
  const format = messageTime(language);
  const timestamp = Number.isNaN(createdAt.getTime()) ? null : <time
    className="local-agent__message-time" dateTime={createdAt.toISOString()} title={format.title.format(createdAt)}>
    {format.time.format(createdAt)}
  </time>;
  return <div className="local-agent__message-actions" role="group" aria-label={t(language, 'agent.message.actions')}>
    {message.role === 'user' && timestamp}
    <button {...identity.action('copy', 'click')} type="button" className="conversation-copy-button" aria-label={copyLabel} title={copyLabel} onClick={onCopy}>
      <AchbitShellIcon name={copied ? 'check' : 'copy'} />
      <span className="conversation-copy-hint" role="status">{t(language, copied ? 'agent.message.copied' : 'agent.message.copy')}</span>
    </button>
    {message.role === 'user' && !origin && !message.replyToInteraction && !message.runId && <button {...identity.action('edit', 'click')} type="button"
      aria-label={t(language, 'agent.message.edit')} title={t(language, canEdit ? 'agent.message.edit' : 'agent.message.editWait')}
      disabled={!canEdit} onClick={onEdit}>
      <AchbitShellIcon name="compose" />
    </button>}
    {message.role === 'assistant' && (['up', 'down'] as const).map((feedback) => {
      const label = t(language, feedback === 'up' ? 'agent.message.helpful' : 'agent.message.notHelpful');
      return <button {...identity.action('feedback', 'click', { feedback })} key={feedback} type="button"
        aria-pressed={message.feedback === feedback} aria-label={label} title={label} disabled={busy}
        onClick={() => onFeedback(message.feedback === feedback ? null : feedback)}>
        <AchbitShellIcon name={feedback === 'up' ? 'thumbUp' : 'thumbDown'} />
      </button>;
    })}
    {message.role === 'assistant' && onBranch && <IconButton {...identity.action('branch', 'click')}
      variant="ghost" size="compact" icon="branch" aria-label={t(language, branching ? 'agent.message.branching' : 'agent.message.branch')}
      disabled={busy || branching} onClick={async () => {
        setBranching(true);
        try { await onBranch(message.messageId); } finally { setBranching(false); }
      }} />}
    {origin?.tip && <IconButton {...identity.action('openSource', 'click')} icon="link" variant="ghost" size="compact"
      aria-label={t(language, 'agent.message.openBranchSource')} onClick={() => openConversationMessage(origin.sessionId, origin.messageId)} />}
    {history}
    {message.role === 'assistant' && timestamp}
  </div>;
}
