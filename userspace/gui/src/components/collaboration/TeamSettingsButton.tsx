import { createContext, useContext, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { IconButton } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { projectText } from './projectView';

export type TeamSettingsTarget = { projectId: string; scopeSessionId: string };
export const TeamSettingsNavigation = createContext<((target: TeamSettingsTarget) => void) | null>(null);

export function TeamSettingsButton({ projectId, sessionId, language }: {
  projectId: string; sessionId: string | null; language: UiLanguage;
}) {
  const navigate = useContext(TeamSettingsNavigation);
  const preparing = useLocalAgentStore(state => !sessionId && (state.submitting || state.modelSettingsBusy || state.subagentSettingsBusy));
  const identity = useUiOwner('collaboration.settings', undefined, { projectId, sessionId });
  const [error, setError] = useState('');
  const label = projectText(language)('settings');
  async function open() {
    setError('');
    try {
      let scopeSessionId = sessionId;
      if (!scopeSessionId) {
        await useLocalAgentStore.getState().prepareDraftCollaboration();
        scopeSessionId = useLocalAgentStore.getState().sessionId;
      }
      if (scopeSessionId) navigate?.({ projectId, scopeSessionId });
    } catch (cause) { setError(String(cause)); }
  }
  return <><IconButton {...identity.action('open', 'click')} data-project-settings icon="settings" size="compact"
    title={label} aria-label={label} disabled={preparing || !navigate} onClick={() => void open()} />
    {error && <CollaborationErrorNotice language={language} error={error}/>}</>;
}
