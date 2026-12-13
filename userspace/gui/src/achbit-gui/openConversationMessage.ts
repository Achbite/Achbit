import { create } from 'zustand';

export interface Destination { sessionId: string; messageId?: string; archivedTitle?: string }
const useNavigation = create<{ destination?: Destination; anchor?: Destination }>(() => ({}));

/** Search hits and branch sources must use the same departure and session
 * selection flow as a sidebar click. A newer navigation supersedes a slow one. */
export function openConversationMessage(sessionId: string, messageId?: string, archivedTitle?: string): void {
  useNavigation.setState({ destination: { sessionId, messageId, archivedTitle }, anchor: undefined });
}

export function onConversationNavigation(
  select: (destination: Destination, current: () => boolean) => Promise<boolean>,
  error: (message: string) => void,
) {
  return useNavigation.subscribe(({ destination }, prior) => {
    if (!destination || prior.destination === destination) return;
    void select(destination, () => useNavigation.getState().destination === destination).then(accepted => {
      if (useNavigation.getState().destination !== destination) return;
      useNavigation.setState({ destination: undefined,
        anchor: accepted && destination.messageId ? destination : undefined });
    }).catch(reason => {
      if (useNavigation.getState().destination !== destination) return;
      useNavigation.setState({ destination: undefined });
      error(String(reason));
    });
  });
}

export function useMessageAnchor(sessionId: string) {
  return useNavigation(state => state.anchor?.sessionId === sessionId ? state.anchor : undefined);
}

export function consumeMessageAnchor(anchor: Destination) {
  if (useNavigation.getState().anchor === anchor) useNavigation.setState({anchor: undefined});
}
