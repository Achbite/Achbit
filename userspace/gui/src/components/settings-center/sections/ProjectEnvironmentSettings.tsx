import { t } from '../../../i18n';
import { NativeSelect } from '../../../ui-components';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import '../settingsCenter.css';
import { useEffect, useRef, useState } from 'react';
import { reconcileSettingFields } from '../settingDraft';
import { useSettingsStore } from '../../../state/settingsStore';
import { windowsShellOptions } from './windowsShellOptions';

type ProjectEnvironment = { kind: 'native'; shell?: 'auto' | 'powershell7' | 'windowsPowerShell' | 'gitBash'; gitBashPath?: string } | { kind: 'wsl'; distribution: string; worker: string };

export default function ProjectEnvironmentSettings({ chinese, projectId }: { chinese: boolean; projectId: string }) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const encoded = useSettingsStore((state) => String(state.effectiveSettings['agent.projectEnvironments'] ?? '{}'));
  const environment = useSettingsStore((state) => state.environment);
  const patch = useSettingsStore((state) => state.patchUserSetting);
  const [target, setTarget] = useState<ProjectEnvironment>({ kind: 'native' });
  const baseline = useRef<{ projectId: string; target: ProjectEnvironment }>({ projectId, target: { kind: 'native' } });
  const [error, setError] = useState<string | null>(null);
  const [configurationError, setConfigurationError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    try {
      const values = JSON.parse(encoded) as Record<string, ProjectEnvironment>;
      if (!values || typeof values !== 'object' || Array.isArray(values)) throw new Error('Invalid project execution settings');
      const next = values[projectId] ?? { kind: 'native' };
      if (!['native', 'wsl'].includes(next.kind)) throw new Error('Invalid project execution environment');
      const previous = baseline.current;
      baseline.current = { projectId, target: next };
      setTarget(current => previous.projectId === projectId ? reconcileSettingFields(current, previous.target, next) : next);
      setConfigurationError(null);
    } catch (error) { setConfigurationError(String(error)); }
  }, [encoded, projectId]);
  let savedTarget: ProjectEnvironment = { kind: 'native' };
  try { savedTarget = JSON.parse(encoded)[projectId] ?? savedTarget; } catch { /* The configuration error is shown below. */ }
  const dirty = JSON.stringify(target) !== JSON.stringify(savedTarget);
  useInterfaceReloadGuard(dirty, t(language, 'settings.projectEnvironmentSettings.workspaceEnvironment'), saving);
  const textDirty = target.kind === 'wsl' ? dirty : target.shell === 'gitBash'
    && target.gitBashPath !== (savedTarget.kind === 'native' ? savedTarget.gitBashPath : undefined);
  const shellOptions = windowsShellOptions([
    { value: 'auto', label: t(language, 'settings.projectEnvironmentSettings.automatic') },
    { value: 'powershell7', label: 'PowerShell 7' },
    { value: 'windowsPowerShell', label: 'Windows PowerShell 5.1' },
    { value: 'gitBash', label: 'Git Bash' },
  ], target.kind === 'native' ? target.shell ?? '' : '', environment);
  const save = async (next = target, replaceDraft = true) => {
    setSaving(true);
    setError(null);
    try {
      const current = String(useSettingsStore.getState().effectiveSettings['agent.projectEnvironments'] ?? '{}');
      const result = await patch('agent.projectEnvironments', JSON.stringify({ ...JSON.parse(current), [projectId]: next }));
      if (result === null) setError(useSettingsStore.getState().errorMessage);
      else setTarget(draft => replaceDraft ? next : reconcileSettingFields(draft, savedTarget, next));
    } catch (error) { setError(String(error)); }
    finally { setSaving(false); }
  };
  return <section className="settings-group">
    <h3 className="settings-card__title">{t(language, 'settings.projectEnvironmentSettings.executionShell')}</h3>
    <div className="settings-card settings-card__body">
      {projectId && <>
        <label className="settings-field settings-field--compact"><span>{t(language, 'settings.projectEnvironmentSettings.runToolsIn')}</span>
          <NativeSelect className="settings-field__select" value={target.kind} disabled={saving}
            onChange={event => {
              if (event.target.value === 'wsl') setTarget({ kind: 'wsl', distribution: '', worker: 'achbit-kernel' });
              else void save({ kind: 'native' });
            }}>
            <option value="native">{t(language, 'settings.projectEnvironmentSettings.native')}</option>
            {(environment?.os === 'windows' || target.kind === 'wsl') && <option value="wsl" disabled={environment?.os !== 'windows'}>WSL</option>}
          </NativeSelect></label>
        {target.kind === 'native' && environment?.os === 'windows' && <>
          <label className="settings-field settings-field--compact"><span>Shell</span>
            <NativeSelect className="settings-field__select" disabled={saving} value={target.shell ?? ''} onChange={event => void save({ ...(savedTarget.kind === 'native' ? savedTarget : { kind: 'native' }), shell: (event.target.value || undefined) as Extract<ProjectEnvironment, {kind: 'native'}>['shell'] }, false)}>
              <option value="">{t(language, 'settings.projectEnvironmentSettings.globalDefault')}</option>
              {shellOptions.map(option => <option key={option.value} value={option.value}>{option.label}</option>)}
            </NativeSelect></label>
          {target.shell === 'gitBash' && <label className="settings-field settings-field--compact"><span>{t(language, 'settings.projectEnvironmentSettings.gitBashPath')}</span>
            <input className="settings-field__input" disabled={saving} value={target.gitBashPath ?? ''} placeholder={t(language, 'settings.projectEnvironmentSettings.autoDetectWhenEmpty')} onChange={event => setTarget({ ...target, gitBashPath: event.target.value })} /></label>}
        </>}
        {target.kind === 'wsl' && <>
          <label className="settings-field settings-field--compact"><span>{t(language, 'settings.projectEnvironmentSettings.wslDistribution')}</span>
            <input className="settings-field__input" value={target.distribution} disabled={saving} placeholder="Ubuntu" onChange={(event) => setTarget({ ...target, distribution: event.target.value })} /></label>
          <label className="settings-field settings-field--compact"><span>{t(language, 'settings.projectEnvironmentSettings.achbitExecutable')}</span>
            <input className="settings-field__input" value={target.worker} disabled={saving} placeholder="/opt/achbit/achbit-kernel" onChange={(event) => setTarget({ ...target, worker: event.target.value })} /></label>
          <p className="settings-field__description">{t(language, 'settings.projectEnvironmentSettings.kernelPath')}</p>
        </>}
        {textDirty && <div className="settings-actions"><button className="settings-button" disabled={saving || !!configurationError || (target.kind === 'wsl' && (!target.distribution.trim() || !target.worker.trim()))} onClick={() => void save()}>{t(language, 'settings.projectEnvironmentSettings.saveEnvironment')}</button></div>}
      </>}
      {(configurationError || error) && <p className="settings-error" role="alert">{configurationError || error}</p>}
    </div>
  </section>;
}
