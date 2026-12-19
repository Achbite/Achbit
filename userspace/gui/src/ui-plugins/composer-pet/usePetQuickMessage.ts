// Private workbench adapter. Desktop skins receive no host, command or draft access.
import { useEffect } from 'react';
import { createLocalAgentStore, useLocalAgentStore } from '../../state/localAgentStore';
import { ConversationRequestError } from '../../services/localAgentApi';
import { isRemoteHost } from '../../services/hostTarget';

type Submit = { request: number; text: string };

type Invoke = (command: string, args: Record<string, unknown>) => Promise<unknown>;

// Submission failures can contain user text. Only report a diagnostic code or error class.
function failureCode(error: unknown) {
  if (error instanceof ConversationRequestError) {
    if (error.code === 'conversation_response_invalid') return error.code;
    return error.status === undefined ? 'ConversationRequestError' : `HTTP ${error.status}`;
  }
  if (error instanceof TypeError) return 'TypeError';
  if (!(error instanceof Error)) return typeof error;
  switch (error.message) {
    case 'pet_workbench_unavailable':
    case 'llm_profile_unavailable':
    case 'conversation_command_reply_identity_mismatch':
      return error.message;
    default:
      return 'Error';
  }
}

function bridgeFailure(error: unknown, text?: string, session?: string | null) {
  // Tauri returns native failures as strings. Never dump the invoke payload.
  if (typeof error !== 'string') return failureCode(error);
  if ((text && error.includes(text)) || (session && error.includes(session))) return 'bridge_error';
  return error;
}

async function startChat(text: string, request: number) {
  const workbench = useLocalAgentStore.getState();
  if (!workbench.runtimeReady || isRemoteHost() || !text.trim()) throw new Error('pet_workbench_unavailable');
  const { profiles, connections, defaultProfileId, pluginCatalog } = workbench;
  if (!profiles.some(p => p.id === defaultProfileId && p.enabled)) throw new Error('llm_profile_unavailable');
  // Share the existing submission flow without navigating away from a live draft.
  const chat = createLocalAgentStore();
  chat.setState({ runtimeReady: true, profiles, connections, defaultProfileId, pluginCatalog });
  chat.getState().startNewSession();
  const accepted = await chat.getState().sendMessage(text);
  void useLocalAgentStore.getState().refreshCatalog().catch(error => {
    console.error('Pet quick chat catalog refresh failed', request, failureCode(error));
  });
  return accepted.sessionId;
}

export async function dispatchPetQuickMessage(
  { request, text }: Submit,
  invoke: Invoke,
  send: (text: string, request: number) => Promise<string>,
) {
  try {
    if (!await invoke('achbit_pet_quick_claim', { request })) return;
  } catch (error) {
    console.error('Pet quick chat claim failed', request, bridgeFailure(error, text));
    return;
  }

  let session: string | null = null;
  try {
    session = await send(text, request);
  } catch (error) {
    console.error('Pet quick chat submission failed', request, failureCode(error));
  }
  // Failure to deliver the receipt must never trigger a second reply or submission.
  try {
    await invoke('achbit_pet_quick_reply', { request, session });
  } catch (error) {
    const outcome = session ? 'acceptance' : 'rejection';
    console.error(`Pet quick chat ${outcome} receipt failed`, request, bridgeFailure(error, text, session));
  }
}

export function usePetQuickMessage(enabled: boolean) {
  useEffect(() => {
    if (!enabled || !window.__TAURI__?.event || !window.__TAURI__?.core?.invoke) return;
    const invoke = window.__TAURI__.core.invoke;
    let stopped = false;
    const stop = window.__TAURI__.event.listen<Submit>('achbit:pet-quick-message', async ({ payload }) => {
      if (stopped || !Number.isSafeInteger(payload.request)) return;
      await dispatchPetQuickMessage(payload, invoke, startChat);
    }).catch(error => {
      console.error('Pet quick chat listener registration failed', bridgeFailure(error));
    });
    return () => {
      stopped = true;
      void stop.then(unlisten => unlisten?.()).catch(error => {
        console.error('Pet quick chat listener removal failed', bridgeFailure(error));
      });
    };
  }, [enabled]);
}
