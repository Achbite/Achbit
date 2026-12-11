import React from 'react';
import type { CollaborationAgentKind, CollaborationRegistration } from '@achbit/protocol';
import { Button, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { useSettingsHelp } from '../settings-center/SettingsHelp';
import type { UiIconName } from '../../ui-components';
import type { UiLanguage } from '../../i18n';
import { projectText } from './projectView';

interface RunnerPreset {
  name: string;
  kind: Exclude<CollaborationAgentKind, 'native'>;
  protocol?: string;
  transport?: CollaborationRegistration['transport'];
}

const presets: RunnerPreset[] = [
  { name: 'Codex CLI', kind: 'codex', protocol: 'Codex app-server' },
  { name: 'DeepSeek Harness', kind: 'dsh', protocol: 'ACP' },
  { name: 'Pi CLI', kind: 'pi', protocol: 'Pi RPC' },
  { name: 'Claude Code', kind: 'custom' },
  { name: 'Antigravity', kind: 'custom', protocol: 'stream-json', transport: 'antigravity-headless' },
  { name: 'Hermes', kind: 'custom' },
];

export function RegistrationHelp({ label, description }: { label: string; description: string }) {
  const { helpId, helpEvents, help } = useSettingsHelp(description, { showOnClick: true });
  return <><IconButton icon="info" size="compact" aria-label={label} title="" aria-describedby={helpId} {...helpEvents} />{help}</>;
}

export function PresetRow({ name, description, icon, onChoose }: { name: string; description: string; icon?: UiIconName; onChoose(): void }) {
  const { helpId, helpEvents, help } = useSettingsHelp(description);
  return <><Button className="project-preset-row" aria-label={name} aria-describedby={helpId} {...helpEvents} onClick={onChoose}>
    {icon && <span className="project-preset-icon"><UiIcon name={icon} size={16} /></span>}{name}<UiIcon name="chevronRight" size={14} />
  </Button>{help}</>;
}

export function RegistrationPicker({ language, onChoose, onCancel }: {
  language: UiLanguage;
  onChoose(draft: CollaborationRegistration): void;
  onCancel(): void;
}) {
  const tr = projectText(language);
  const choose = (preset?: RunnerPreset) => {
    const kind = preset?.kind ?? 'custom';
    onChoose({
      id: crypto.randomUUID(), kind, name: preset?.name ?? '', executable: '',
      model: '', effort: '', enabled: false, networkAccess: false, revision: 0,
      ...(preset?.transport && { transport: preset.transport }),
      ...(kind === 'codex' && { accountProfile: 'official' as const }),
    });
  };
  return <section className="project-registration-picker" aria-label={tr('register')}>
    <PanelHeader><div className="project-registration-heading"><h2 className="settings-title">{tr('register')}</h2>
      <RegistrationHelp label={tr('setupHelp')} description={tr('setupChatHint')} /></div>
      <Button onClick={onCancel}>{tr('cancel')}</Button></PanelHeader>
    <div className="project-preset-list">
      {presets.map(preset => <PresetRow key={preset.name} name={preset.name} icon={preset.kind === 'custom' ? 'code' : 'terminal'}
        description={preset.protocol ? tr('protocolHint', { protocol: preset.protocol }) : tr('oneShotSetupHint', { name: preset.name })}
        onChoose={() => choose(preset)} />)}
      <PresetRow name={tr('customRunner')} icon="code" description={tr('customRunnerHint')} onChoose={() => choose()} />
    </div>
  </section>;
}
