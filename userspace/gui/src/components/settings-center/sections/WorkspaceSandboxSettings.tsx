import { Button } from '../../../ui-components';
import { useState } from 'react';
import { initializeWorkspaceSandbox } from '../../../services/apiClient';
import { useSettingsStore } from '../../../state/settingsStore';

export default function WorkspaceSandboxSettings({ chinese, executable }: { chinese: boolean; executable?: string }) {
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
    <dt>{chinese ? '工作区 Shell' : 'Workspace Shell'}</dt>
    <dd>
      <span>{available ? (chinese ? '可用' : 'Available') : (chinese ? '尚不可用' : 'Unavailable')}</span>
      {' · '}<span className="settings-system-path">{executable || (chinese ? '未找到所选 Shell' : 'Selected shell not found')}</span>
      {sandbox?.reason && <p className="settings-field__description">{sandbox.reason}</p>}
      {environment?.os === 'windows' && !sandbox?.available && <div>
        <Button variant="secondary" disabled={pending} onClick={() => void initialize()}>
          {pending ? (chinese ? '正在检查…' : 'Checking…') : (chinese ? '检查 Windows 支持' : 'Check Windows support')}
        </Button>
      </div>}
      {error && <p className="settings-error" role="alert">{error}</p>}
    </dd>
  </>;
}
