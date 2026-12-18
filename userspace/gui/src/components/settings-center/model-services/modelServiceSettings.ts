import type { ApiResponse } from '@achbit/protocol';
import { normalizeUiLanguage } from '../../../i18n';
import { useSettingsStore } from '../../../state/settingsStore';

export function useModelLanguage() {
  const language = normalizeUiLanguage(useSettingsStore(s => s.effectiveSettings['workbench.language']));
  return { language };
}

export class ModelServiceError extends Error {
  constructor(readonly code: string | undefined, message: string) {
    super(message);
  }
}

export function requireServiceData<T>(response: ApiResponse<T>): T {
  if (!response.ok || response.data === undefined) {
    const detail = response.data;
    const callback = response.error === 'authentication_start_failed' && detail && typeof detail === 'object'
      && 'reason' in detail && detail.reason === 'oauth_callback_bind_failed';
    throw new ModelServiceError(callback ? 'oauth_callback_bind_failed' : response.error,
      response.message ?? response.error ?? 'Empty service response');
  }
  return response.data;
}

export function asServiceError(reason: unknown): Error {
  return reason instanceof Error ? reason : new Error(String(reason));
}

export function serviceErrorMessage(error: unknown) { return error instanceof Error ? error.message : String(error); }
