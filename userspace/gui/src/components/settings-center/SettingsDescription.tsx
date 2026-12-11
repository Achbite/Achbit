import type { ReactNode } from 'react';

export function SettingsDescription({ id, children }: { id?: string; children: ReactNode }) {
  return children ? <span id={id} className="settings-field__description">{children}</span> : null;
}
