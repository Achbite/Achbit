import { t } from '../../../i18n';
import { Button } from '../../../ui-components';
import { useState } from 'react';
import { initializeWorkspaceSandbox } from '../../../services/apiClient';
import { useSettingsStore } from '../../../state/settingsStore';

export default function WorkspaceSandboxSettings({ chinese, executable }: { chinese: boolean; executable?: string }) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const environment = useSettingsStore((state) => state.environment);
  const reload = useSettingsStore((state) => state.loadUserSettings);
  const sandbox = environment?.workspaceSandbox as { available?: boolean; reason?: string } | undefined;
  const available = sandbox?.available && environment?.shellAvailable !== false;
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const initialize = async () => {
    setPending(true); setError(null);
    try {
      const result = await initializeWorkspaceSandbox();
      if (!result.ok) throw new Error(result.message || result.error || 'Sandbox support check failed');
      await reload();
    } catch (error) { setError(String(error)); }
    finally { setPending(false); }
  };
  return <>
    <dt>{t(language, 'settings.workspaceSandboxSettings.workspaceShell')}</dt>
    <dd>
      <span>{available ? (t(language, 'settings.workspaceSandboxSettings.available')) : (t(language, 'settings.workspaceSandboxSettings.unavailable'))}</span>
      {' · '}<span className="settings-system-path">{executable || (t(language, 'settings.workspaceSandboxSettings.selectedShellNotFound'))}</span>
      {sandbox?.reason && <p className="settings-field__description">{sandbox.reason}</p>}
      {environment?.os === 'windows' && !sandbox?.available && <div>
        <Button variant="secondary" disabled={pending} onClick={() => void initialize()}>
          {pending ? (t(language, 'settings.workspaceSandboxSettings.checking')) : (t(language, 'settings.workspaceSandboxSettings.checkWindowsSupport'))}
        </Button>
      </div>}
      {error && <p className="settings-error" role="alert">{error}</p>}
    </dd>
  </>;
}
