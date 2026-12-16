import { t, type UiLanguage } from '../../i18n';
import type { ConversationEvent } from '../../services/conversationEvents';

/** An audio failure says nothing about popup delivery, and vice versa. */
export function completionDeliveryError(language: UiLanguage, reason: unknown): string {
  const messages: string[] = [];
  if (reason && typeof reason === 'object') {
    if ('sound' in reason && typeof reason.sound === 'string') {
      messages.push(t(language, 'achbitGui.notification.soundFailed', { error: reason.sound }));
    }
    if ('popup' in reason && typeof reason.popup === 'string') {
      messages.push(t(language, 'achbitGui.notification.popupFailed', { error: reason.popup }));
    }
  }
  return messages.join(' ') || t(language, 'achbitGui.notification.failed', { error: String(reason) });
}

/** Only new Host settlement events can notify; history snapshots and ready boundaries cannot. */
export class CompletionNotifications {
  private seen = new Map<string, { runId: string; sequence: number }>();

  accept(event: ConversationEvent): boolean {
    if (event.type !== 'settled' || event.outcome !== 'completed') return false;
    const previous = this.seen.get(event.sessionId);
    if (previous && (event.eventSequence <= previous.sequence || event.runId === previous.runId)) return false;
    this.seen.set(event.sessionId, { runId: event.runId, sequence: event.eventSequence });
    return true;
  }
}
