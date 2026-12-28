import type { InteractionProjection } from '@achbit/protocol';
import { useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { localizedError, t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { MarkdownContent, MarkdownInline } from './BufferedMarkdown';
import { Button } from '../../ui-components';
import { useConversationRowState } from './ConversationVirtualRow';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { InputSend } from './InputSend';
import { InteractionOptions } from './InteractionOptions';
import { interactionResponseLabel } from './interactionPresentation';
import { submitReplyOnEnter } from './replyKeyboard';
import { observeComposerTextareaWidth, resizeComposerTextarea } from './conversationComposerBoundary';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useConversationSessionId } from './ConversationSessionScope';

/** Answers identify the journal question, even while another Provider turn runs. */
export function InteractionCard({ interaction, language, onRespond, disabled = false,
  answerInComposer = false, onFocusComposer, scrollablePrompt = false, promptSource, literalPrompt, draft, onDraftChange, renderError }: {
  interaction: InteractionProjection; language: UiLanguage;
  onRespond?: (response: string, interactionId: string) => Promise<unknown>;
  disabled?: boolean;
  answerInComposer?: boolean;
  scrollablePrompt?: boolean;
  promptSource?: string;
  literalPrompt?: boolean;
  renderError?(error: string): ReactNode;
  onFocusComposer?: () => void;
  draft?: string;
  onDraftChange?: (interactionId: string, text: string) => void;
}) {
  const identity = useUiOwner('conversation.question', undefined, {
    sessionId: useConversationSessionId(), interactionId: interaction.interactionId,
  });
  const respond = useLocalAgentStore(state => state.respondInteraction);
  const [localText, setLocalText] = useConversationRowState(`question:${interaction.interactionId}:draft`, '');
  const text = draft ?? localText;
  const setText = (value: string) => { if (onDraftChange) onDraftChange(interaction.interactionId, value); else setLocalText(value); };
  const [sending, setSending] = useState(false);
  const sendingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const pending = interaction.status === 'pending';
  const foreground = pending && answerInComposer;
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    if (textareaRef.current) resizeComposerTextarea(textareaRef.current);
  }, [text, pending, interaction.allowFreeform, foreground]);
  useLayoutEffect(() => observeComposerTextareaWidth(textareaRef.current), [pending, interaction.allowFreeform, foreground]);
  const answer = async (response: string) => {
    if (!pending || sendingRef.current || disabled || !response.trim()) return;
    sendingRef.current = true;
    setSending(true); setError(null);
    try { await (onRespond ?? respond)(response, interaction.interactionId); setText(''); }
    catch (reason) { setError(reason instanceof Error ? reason.message : String(reason)); }
    finally { sendingRef.current = false; setSending(false); }
  };
  const compact = scrollablePrompt && pending && !foreground;
  const panel = compact ? ' local-agent__interaction-panel local-agent__question-card' : '';
  return <article className={`local-agent__question${panel}${foreground ? ' local-agent__question--foreground' : ''}`} aria-label={t(language, 'agent.question.title')} aria-busy={sending}>
    {foreground ? <header className="local-agent__question-summary">
      <span className="local-agent__question-summary-text">
        <AchbitShellIcon name="question" size={16} />
        <span><MarkdownInline>{interaction.prompt}</MarkdownInline></span>
      </span>
      <Button {...identity.action('focus-answer', 'click')} size="compact" onClick={onFocusComposer}>
        {t(language, 'agent.question.answerInComposer')}
      </Button>
    </header> : <header className={compact ? 'local-agent__interaction-panel-heading' : undefined}>
      <span className={compact ? 'local-agent__interaction-caption' : undefined}>{t(language, pending ? interaction.kind === 'confirmation' ? 'agent.interaction.confirmation' : 'agent.interaction.question' : `agent.question.${interaction.status}`)}</span>
      {pending && interaction.allowFreeform && <Button size="compact" {...identity.action('skip', 'click')} className="local-agent__question-skip" type="button" disabled={sending || disabled}
        onClick={() => { void answer(t(language, 'agent.interaction.skip')); }}>{t(language, 'agent.interaction.skip')}</Button>}
    </header>}
    {!foreground && <div className={compact ? 'local-agent__question-details local-agent__interaction-document-scroll local-agent__interaction-prompt' : 'local-agent__question-details'}
      tabIndex={scrollablePrompt ? 0 : undefined} role={scrollablePrompt ? 'region' : undefined}
      aria-label={scrollablePrompt ? t(language, 'agent.interaction.details') : undefined}>
      {promptSource && <span className="local-agent__question-source">{promptSource} · </span>}
      {literalPrompt
        ? <pre className="local-agent__decision-command"><code dir="ltr">{interaction.prompt}</code></pre>
        : <MarkdownContent decisionProse>{interaction.prompt}</MarkdownContent>}
    </div>}
    {pending && !foreground && <>
      <InteractionOptions interactionId={interaction.interactionId} surface="card" options={interaction.options} disabled={sending || disabled} onAnswer={response => { void answer(response); }} />
      {interaction.allowFreeform && <form className="local-agent__question-form" onSubmit={event => { event.preventDefault(); void answer(text); }}>
        <textarea {...identity.action('input', 'type')} ref={textareaRef} aria-label={t(language, 'agent.question.answer')} placeholder={t(language, 'agent.composer.placeholder.interaction')} value={text} disabled={sending || disabled}
          onChange={event => setText(event.target.value)} onKeyDown={submitReplyOnEnter} rows={1} />
        <InputSend {...identity.action('submit', 'click')} disabled={sending || disabled || !text.trim()}
          aria-label={t(language, 'agent.question.answer')} title={t(language, 'agent.composer.sendEnter')} />
      </form>}
    </>}
    {interaction.status === 'answered' && <p className="local-agent__question-answer">{interactionResponseLabel(interaction, interaction.response ?? '')}</p>}
    {error && (renderError ? renderError(error) : <p role="alert">{localizedError(language, error)}</p>)}
  </article>;
}
