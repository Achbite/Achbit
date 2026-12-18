import { useEffect, useId, useRef, useState } from 'react';
import type { QueuedInputProjection } from '@achbit/protocol';
import { Button, CloseButton, IconButton, UiIcon } from '../../ui-components';
import { dismissUnappliedInputs, markUnappliedInputsSeen, readDismissedUnappliedInputs, readSeenUnappliedInputs, subscribeUnappliedInputReminders } from '../../state/unappliedInputReminders';
import { whenRecoveryOfferIsVisible } from './visibleRecoveryOffer';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { t, type UiLanguage } from '../../i18n';

export interface UnappliedRecovery {
  restoredIds: string[];
  resubmittedIds?: readonly string[];
  inDecision: boolean;
  canUndo: boolean;
  restore(inputs: readonly QueuedInputProjection[], append?: boolean): void;
  undo(): void;
}

/** History stays evidence. Recovery writes only the ordinary message draft. */
export function UnappliedInputs({ sessionId, inputs, language, copiedId, onCopy, onOpenReference, recovery }: {
  sessionId: string;
  inputs: readonly QueuedInputProjection[];
  language: UiLanguage;
  copiedId: string | null;
  onCopy(id: string, text: string): void;
  onOpenReference(reference: QueuedInputProjection['filesystemReferences'][number]): void;
  recovery?: UnappliedRecovery;
}) {
  const identity = useUiOwner('conversation.unapplied-inputs', undefined, { sessionId });
  const [expanded, setExpanded] = useState(false);
  const detailsId = useId(), historyId = useId();
  const offerLabel = useRef<HTMLSpanElement>(null);
  // Freeze the initial read for this visit: recording exposure must not take an action out from under the user.
  const [seenOnEntry] = useState(() => new Set(readSeenUnappliedInputs(sessionId)));
  const [historyOpen, setHistoryOpen] = useState(false);
  const [dismissedIds, setDismissedIds] = useState(() => readDismissedUnappliedInputs(sessionId));
  useEffect(() => subscribeUnappliedInputReminders(sessionId, setDismissedIds), [sessionId]);
  const [confirmation, setConfirmation] = useState<QueuedInputProjection[] | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  const retained = inputs.filter(input => input.status === 'notApplied'
    && !dismissedIds.includes(input.commandId)
    && !recovery?.resubmittedIds?.includes(input.commandId)
    && !recovery?.restoredIds.includes(input.commandId));
  const fresh = retained.filter(input => !seenOnEntry.has(input.commandId));
  const past = retained.filter(input => seenOnEntry.has(input.commandId));
  const browsingPast = historyOpen && past.length > 0;
  const history = browsingPast ? past : fresh;
  const offerKey = !browsingPast && fresh.length ? JSON.stringify(fresh.map(input => input.commandId)) : null;
  useEffect(() => {
    if (!offerKey || !offerLabel.current) return;
    return whenRecoveryOfferIsVisible(offerLabel.current, () => markUnappliedInputsSeen(sessionId, JSON.parse(offerKey)));
  }, [offerKey, sessionId]);
  if (!retained.length) return null;
  const toggleDetails = () => {
    // Opening details is also an explicit presentation, including keyboard/assistive input.
    if (!expanded) markUnappliedInputsSeen(sessionId, fresh.map(input => input.commandId));
    setExpanded(!expanded);
  };
  const restore = (items: QueuedInputProjection[], append = false) => {
    try {
      recovery?.restore(items, append);
      setConfirmation(null);
      setFeedback(null);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      if (message === 'composer_restore_append_confirmation') { setConfirmation(items); setFeedback(null); }
      else setFeedback(message === 'message_filesystem_reference_limit'
        ? (t(language, 'conversation.unappliedInputs.attachmentLimit'))
        : message === 'composer_restore_resource_conflict' ? (t(language, 'conversation.unappliedInputs.attachmentConflict')) : message);
    }
  };
  const dismiss = () => {
    try {
      setDismissedIds(dismissUnappliedInputs(sessionId, history.map(input => input.commandId)));
      setHistoryOpen(false);
      setExpanded(false);
      setConfirmation(null);
      setFeedback(null);
    } catch (cause) {
      setFeedback(`${t(language, 'conversation.unappliedInputs.dismissalFailed')}: ${cause instanceof Error ? cause.message : String(cause)}`);
    }
  };
  const actions = history.length > 0 && <>
    <div className="local-agent__continuity-line">
      {!browsingPast && <span ref={offerLabel} className="local-agent__unapplied-label"><UiIcon name="session" size={15} />
        <span>{t(language, 'conversation.unappliedInputs.unappliedMessages', { length: fresh.length })}</span></span>}
      <div className="local-agent__continuity-actions">
        {recovery && <Button size="compact" {...identity.action('restore-all', 'click')}
          onClick={event => { event.preventDefault(); restore(history); }}>{t(language, 'conversation.unappliedInputs.restoreToDraft')}</Button>}
        {!browsingPast && <Button size="compact" {...identity.action('toggle', 'click')} aria-expanded={expanded} aria-controls={detailsId}
          onClick={event => { event.preventDefault(); toggleDetails(); }}>
          {t(language, 'conversation.unappliedInputs.details')}<span style={{ display: 'inline-flex', transform: expanded ? 'rotate(180deg)' : undefined }}><UiIcon name="chevronDown" size={14} /></span>
        </Button>}
        <CloseButton size="compact" {...identity.action('dismiss', 'click')}
          aria-label={t(language, 'conversation.unappliedInputs.dismissReminder')}
          title={t(language, 'conversation.unappliedInputs.keepMessages')}
          onClick={event => { event.preventDefault(); dismiss(); }} />
      </div>
    </div>
    {confirmation && <div className="local-agent__continuity-line" role="status">
      <span>{t(language, 'conversation.unappliedInputs.appendToDraft')}</span>
      <Button size="compact" {...identity.action('confirm-append', 'click')} onClick={event => { event.preventDefault(); restore(confirmation, true); }}>{t(language, 'conversation.unappliedInputs.append')}</Button>
      <Button size="compact" onClick={event => { event.preventDefault(); setConfirmation(null); }}>{t(language, 'conversation.unappliedInputs.cancel')}</Button>
    </div>}
    {feedback && <div className="local-agent__continuity-line" role="status"><span>{feedback}</span></div>}
    <div id={detailsId} hidden={!expanded && !browsingPast}>
      <p>{t(language, 'conversation.unappliedInputs.recoveryNotice')}</p>
      {history.map(input => <article key={input.commandId} className="local-agent__unapplied-input" data-queued-command={input.commandId}>
        <div className="local-agent__unapplied-input-text">
          {input.text && <pre>{input.text}</pre>}
          {!!input.filesystemReferences.length && <div className="local-agent__message-attachments">{input.filesystemReferences.map(reference => <Button key={reference.referenceId}
            {...identity.action('open-reference', 'click', { commandId: input.commandId, referenceId: reference.referenceId })}
            onClick={() => onOpenReference(reference)}><UiIcon name={reference.kind === 'directory' ? 'folder' : 'file'} size={14} />{reference.displayName}</Button>)}</div>}
          {!!input.pluginSelections.length && <div className="local-agent__unapplied-input-plugins">{input.pluginSelections.map(plugin => <span key={plugin.selectionId}>@{plugin.label}</span>)}</div>}
          {!!input.guidanceReferences?.length && <div className="local-agent__unapplied-input-plugins">{input.guidanceReferences.map(item => <span key={item.referenceId}>{item.label}</span>)}</div>}
        </div>
        <div className="local-agent__continuity-actions">
          {recovery && history.length > 1 && <Button size="compact"
            {...identity.action('restore', 'click', { commandId: input.commandId })} onClick={() => restore([input])}>{t(language, 'conversation.unappliedInputs.restore')}</Button>}
          {input.text && <IconButton size="compact" icon={copiedId === `unapplied:${input.commandId}` ? 'check' : 'copy'}
            {...identity.action('copy', 'click', { commandId: input.commandId })}
            aria-label={t(language, 'conversation.unappliedInputs.copyUnappliedMessage')} onClick={() => onCopy(`unapplied:${input.commandId}`, input.text)} />}
        </div>
      </article>)}
    </div>
  </>;
  return <section className="local-agent__unapplied-inputs" aria-label={t(language, 'conversation.unappliedInputs.messagesNotApplied')}>
    {!browsingPast && actions}
    {past.length > 0 && <div aria-live="off">
      <Button size="compact" {...identity.action('history', 'click')} aria-expanded={browsingPast} aria-controls={historyId}
        onClick={event => { event.preventDefault(); setHistoryOpen(!browsingPast); setExpanded(false); setConfirmation(null); setFeedback(null); }}>
        {t(language, 'conversation.unappliedInputs.unsentMessageHistory', { length: past.length })}
        <span style={{ display: 'inline-flex', transform: browsingPast ? 'rotate(180deg)' : undefined }}><UiIcon name="chevronDown" size={14} /></span>
      </Button>
      <div id={historyId} hidden={!browsingPast}>{browsingPast && actions}</div>
    </div>}
  </section>;
}
