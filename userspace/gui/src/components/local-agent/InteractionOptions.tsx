import type { InteractionProjection } from '@achbit/protocol';
import { Button } from '../../ui-components';
import { MarkdownInline } from './BufferedMarkdown';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useConversationSessionId } from './ConversationSessionScope';

/** Both answer surfaces submit the stable option ID, never its display label. */
export function InteractionOptions({ options, disabled, onAnswer, interactionId, surface, primaryAction }: {
  options: InteractionProjection['options'];
  disabled: boolean;
  interactionId: string;
  surface: 'composer' | 'card';
  onAnswer(response: string): void;
  /** Permission buttons use the supplied choices with their primary action last. */
  primaryAction?(optionId: string): boolean;
}) {
  const identity = useUiOwner('conversation.options', undefined, {
    sessionId: useConversationSessionId(), interactionId, surface,
  });
  if (!options?.length) return null;
  const action = (id: string) => identity.action('answer', 'click', { optionId: id });
  if (primaryAction) {
    const ordered = [...options].sort((a, b) => Number(primaryAction(a.id)) - Number(primaryAction(b.id)));
    return <>{ordered.map(({ id, label, description }) =>
      <Button key={id} {...action(id)} size="compact" disabled={disabled} title={description}
        className={primaryAction(id) ? 'local-agent__decision-allow' : undefined}
        onClick={() => onAnswer(id)}>{label}</Button>)}</>;
  }
  return <div className="local-agent__question-options">
    {options.map((option, index) => <Button {...action(option.id)} className="local-agent__question-choice" key={option.id} type="button" disabled={disabled}
      title={option.description ? `${option.label}\n\n${option.description}` : option.label}
      onClick={() => onAnswer(option.id)}>
      <span className="local-agent__question-option-marker" aria-hidden="true">{index + 1}</span>
      <span className="local-agent__question-option-copy">
        <strong><MarkdownInline>{option.label}</MarkdownInline></strong>
        {option.description && <span className="local-agent__question-description"><MarkdownInline>{option.description}</MarkdownInline></span>}
      </span>
    </Button>)}
  </div>;
}
