import { useContext, useId } from 'react';
import type { InteractionProjection, ProjectionMessage } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { useConversationRowState } from './ConversationVirtualRow';
import { MarkdownContent, MarkdownInline } from './BufferedMarkdown';
import { RichContentScope } from './RichContentIdentity';
import { messageDisplayText } from './interactionPresentation';

export function InteractionReplyQuote({ sessionId, interactionId, prompt, language, onToggle }: {
  sessionId: string | undefined; interactionId: string; prompt: string; language: UiLanguage; onToggle?(node: HTMLElement): void;
}) {
  const contentTarget = useContext(RichContentScope);
  const headingId = useId();
  const identity = useUiOwner('conversation.answered-question', undefined, { sessionId, interactionId });
  const [expanded, setExpanded] = useConversationRowState('interaction-reply:expanded', false);
  const toggleLabel = language === 'zh-CN'
    ? (expanded ? '收起问题' : '展开问题')
    : (expanded ? 'Collapse question' : 'Expand question');
  const [first, ...rest] = prompt.trim().split(/\n\s*\n/);
  // Block Markdown and links keep their original renderer outside the disclosure button.
  const proseHeading = first && !/\n|^\s*(?:[#>|`~]|[-*+]\s|\d+[.)]\s)|\[[^\]]*\]\(|https?:\/\//m.test(first);
  const heading = proseHeading ? first : t(language, 'agent.question.title');
  const details = proseHeading ? rest.join('\n\n') : prompt;
  return <div className="conversation-answered-question">
    <button type="button" {...identity.action('toggle', 'click')} className="conversation-answered-question-toggle"
      data-conversation-disclosure={`answered-question:${interactionId}`} aria-expanded={expanded} aria-label={toggleLabel} aria-describedby={headingId} title={toggleLabel}
      onClick={event => { onToggle?.(event.currentTarget); setExpanded(value => !value); }}>
      <AchbitShellIcon name="question" size={14} /><span id={headingId}><MarkdownInline>{heading}</MarkdownInline></span>
      <AchbitShellIcon name="chevronDown" size={12} />
    </button>
    {expanded && details && <div className="conversation-answered-question-body"><RichContentScope.Provider value={contentTarget ? { ...contentTarget, contentKey: 'interaction-reply' } : null}><MarkdownContent>{details}</MarkdownContent></RichContentScope.Provider></div>}
  </div>;
}

/** Readers use the same recorded question and selected label as the main conversation. */
export function ReaderInteractionAnswer({sessionId, message, interactions, language}: {
  sessionId:string; message:ProjectionMessage; interactions:InteractionProjection[]; language:UiLanguage;
}) {
  const reply = message.replyToInteraction;
  return <>{reply && <InteractionReplyQuote sessionId={sessionId} interactionId={reply.interactionId} prompt={reply.prompt} language={language}/>}
    <MarkdownContent>{messageDisplayText(message,interactions)}</MarkdownContent></>;
}
