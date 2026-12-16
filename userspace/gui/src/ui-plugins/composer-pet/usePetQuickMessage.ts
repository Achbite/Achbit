// Private workbench adapter. Desktop skins receive no host, command or draft access.
import { useEffect } from 'react';
import { createLocalAgentStore, useLocalAgentStore } from '../../state/localAgentStore';
import { isRemoteHost } from '../../services/hostTarget';

type Submit = { request: number; text: string };

async function startChat(text: string) {
  const workbench = useLocalAgentStore.getState();
  if (!workbench.runtimeReady || isRemoteHost() || !text.trim()) throw new Error('pet_workbench_unavailable');
  const { profiles, connections, defaultProfileId, pluginCatalog } = workbench;
  if (!profiles.some(p => p.id === defaultProfileId && p.enabled)) throw new Error('llm_profile_unavailable');
  // Share the existing submission flow without navigating away from a live draft.
  const chat = createLocalAgentStore();
  chat.setState({ runtimeReady: true, profiles, connections, defaultProfileId, pluginCatalog });
  chat.getState().startNewSession();
  const accepted = await chat.getState().sendMessage(text);
  void useLocalAgentStore.getState().refreshCatalog().catch(() => {});
  return accepted.sessionId;
}

export function usePetQuickMessage(enabled: boolean) {
  useEffect(() => {
    if (!enabled || !window.__TAURI__?.event || !window.__TAURI__?.core?.invoke) return;
    const invoke = window.__TAURI__.core.invoke;
    let stopped = false;
    const stop = window.__TAURI__.event.listen<Submit>('achbit:pet-quick-message', async ({ payload }) => {
      if (stopped || !Number.isSafeInteger(payload.request)) return;
      const claimed = await invoke<boolean>('achbit_pet_quick_claim', { request: payload.request }).catch(() => false);
      if (!claimed) return;
      let session: string | null = null;
      try { session = await startChat(payload.text); }
      catch (error) { console.error('Pet quick chat', error instanceof Error ? error.name : 'submission_failed'); }
      await invoke('achbit_pet_quick_reply', { request: payload.request, session }).catch(() => {});
    });
    return () => { stopped = true; void stop.then(unlisten => unlisten()); };
  }, [enabled]);
}
