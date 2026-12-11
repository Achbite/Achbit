import type { ReactNode } from 'react';
import { SettingsDescription } from '../SettingsDescription';

export function ModelSettingsHelp({ children, label }: { children: ReactNode; label?: string }) {
  return <SettingsDescription>{label && label !== '*' && <strong>{label} · </strong>}{children}</SettingsDescription>;
}
