import { t } from '../../../i18n';
import { Button, NativeSelect } from '../../../ui-components';
import { useInterfaceReloadGuard } from '../../../services/interfaceReload';
import '../settingsCenter.css';
import { useEffect, useMemo, useRef, useState } from 'react';
import { reconcileSettingFields } from '../settingDraft';
import { useSettingsStore } from '../../../state/settingsStore';
import { windowsShellOptions } from './windowsShellOptions';
import { PROJECT_ENVIRONMENTS, readProjectEnvironments, type ProjectEnvironment } from '../../../state/projectEnvironments';

export default function ProjectEnvironmentSettings({ chinese, projectId }: { chinese: boolean; projectId: string }) {
  const language = chinese ? 'zh-CN' : 'en-US';
  // The editor needs the original value, including a recoverable legacy object.
  const raw = useSettingsStore(state => state.userSettings[PROJECT_ENVIRONMENTS]);
  const settings = useMemo(() => readProjectEnvironments(raw), [raw]);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  useInterfaceReloadGuard(false, t(language, 'settings.projectEnvironmentSettings.workspaceEnvironment'), saving);

  async function save(projects: Record<string, ProjectEnvironment>) {
    const state = useSettingsStore.getState();
    setError(null);
    setSaving(true);
    try {
      const result = await state.patchUserSetting(PROJECT_ENVIRONMENTS, JSON.stringify(projects), {
        value: raw,
        conflictMessage: t(language, 'settings.projectEnvironmentSettings.changed'),
      });
      if (result !== null) return true;
      setError(useSettingsStore.getState().errorMessage ?? t(language, 'settings.edit.failed'));
    } catch (reason) { setError(String(reason)); }
    finally { setSaving(false); }
    return false;
  }

  return <section className="settings-group">
    <h3 className="settings-card__title">{t(language, 'settings.projectEnvironmentSettings.executionShell')}</h3>
    <div className="settings-card settings-card__body">
      {!settings.valid ? <p className="settings-error" role="alert">
        {t(language, 'settings.projectEnvironmentSettings.invalid')} {settings.detail}
      </p> : settings.legacy ? <>
        <p className="settings-field__description">{t(language, 'settings.projectEnvironmentSettings.legacy')}</p>
        <div className="settings-actions"><Button variant="primary" disabled={saving} onClick={() => save(settings.projects)}>
          {t(language, 'settings.projectEnvironmentSettings.repair')}
        </Button></div>
      </> : projectId && <ProjectEnvironmentEditor key={projectId} language={language} saving={saving}
        savedTarget={Object.hasOwn(settings.projects, projectId) ? settings.projects[projectId] : nativeTarget}
        publish={target => save({ ...settings.projects, [projectId]: target })} />}
      {error && <p className="settings-error" role="alert">{error}</p>}
    </div>
  </section>;
}

const nativeTarget: ProjectEnvironment = { kind: 'native' };

function ProjectEnvironmentEditor({ language, savedTarget, saving, publish }: {
  language: 'zh-CN' | 'en-US'; savedTarget: ProjectEnvironment; saving: boolean;
  publish: (target: ProjectEnvironment) => Promise<boolean>;
}) {
  const environment = useSettingsStore(state => state.environment);
  const [target, setTarget] = useState(savedTarget);
  const baseline = useRef(savedTarget);
  useEffect(() => {
    const previous = baseline.current;
    baseline.current = savedTarget;
    setTarget(current => reconcileSettingFields(current, previous, savedTarget));
  }, [savedTarget]);
  const dirty = JSON.stringify(target) !== JSON.stringify(savedTarget);
  useInterfaceReloadGuard(dirty, t(language, 'settings.projectEnvironmentSettings.workspaceEnvironment'));
  const textDirty = target.kind === 'wsl' ? dirty : target.shell === 'gitBash'
    && target.gitBashPath !== (savedTarget.kind === 'native' ? savedTarget.gitBashPath : undefined);
  const shellOptions = windowsShellOptions([
    { value: 'auto', label: t(language, 'settings.projectEnvironmentSettings.automatic') },
    { value: 'powershell7', label: 'PowerShell 7' },
    { value: 'windowsPowerShell', label: 'Windows PowerShell 5.1' },
    { value: 'gitBash', label: 'Git Bash' },
  ], target.kind === 'native' ? target.shell ?? '' : '', environment);
  const save = async (next = target, replaceDraft = true) => {
    if (await publish(next)) {
      setTarget(draft => replaceDraft ? next : reconcileSettingFields(draft, savedTarget, next));
    }
  };
  return <>
    <label className="settings-field settings-field--compact"><span>{t(language, 'settings.projectEnvironmentSettings.runToolsIn')}</span>
      <NativeSelect className="settings-field__select" value={target.kind} disabled={saving}
        onChange={event => {
          if (event.target.value === 'wsl') setTarget({ kind: 'wsl', distribution: '', worker: 'achbit-kernel' });
          else if (event.target.value === 'native') void save({ kind: 'native' });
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
    {textDirty && <div className="settings-actions"><Button variant="primary" disabled={saving || (target.kind === 'wsl' && (!target.distribution.trim() || !target.worker.trim()))} onClick={() => void save()}>{t(language, 'settings.projectEnvironmentSettings.saveEnvironment')}</Button></div>}
  </>;
}
