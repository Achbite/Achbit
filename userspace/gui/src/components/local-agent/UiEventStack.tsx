import { useState } from 'react';
import './uiEventStack.css';
import { uiEvents, type UiEventTone } from '../../state/uiEvents';
import { useUiEvents } from '../../state/useUiEvents';
import { t, type UiLanguage } from '../../i18n';
import { Button, CloseButton, UiIcon, type UiIconName } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';

const TONE_ICONS: Record<UiEventTone, UiIconName> = { info: 'info', success: 'check', warning: 'warning' };

/** Lead with the latest warning. Expiry and dismissal still belong to each notice. */
export function UiEventStack({ sessionId, language }: { sessionId?: string | null; language: UiLanguage }) {
  const identity = useUiOwner('conversation.notices', undefined, { sessionId });
  const events = useUiEvents(sessionId);
  const [expandedId, setExpandedId] = useState<string>();
  const main = events.findLast(event => event.tone === 'warning') ?? events.at(-1);
  if (!main) return null;
  const expanded = expandedId === main.id;
  const more = events.length - 1;
  const dismissLabel = t(language, 'agent.error.dismiss');
  return <aside className="local-agent__ui-events" role="status" aria-live="polite">
    {(expanded ? events : [main]).map(event => <div key={event.id} className={`local-agent__ui-event local-agent__ui-event--${event.tone}`}>
      <UiIcon name={TONE_ICONS[event.tone]} size={15} />
      <span>{event.text}</span>
      {more > 0 && event === main && <Button size="compact" variant="secondary"
        aria-expanded={expanded} aria-label={expanded ? undefined : t(language, 'conversation.notices.showMore', { count: more })}
        onClick={() => setExpandedId(expanded ? undefined : main.id)}>
        {expanded ? t(language, 'conversation.notices.collapse') : `+${more}`}
      </Button>}
      <CloseButton size="compact" aria-label={dismissLabel} title={dismissLabel}
        {...identity.action('dismiss', 'click', { eventId: event.id })} onClick={() => uiEvents.dismiss(event.id)} />
    </div>)}
  </aside>;
}
