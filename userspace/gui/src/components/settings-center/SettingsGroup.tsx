import { useId, type ReactNode } from 'react';

export default function SettingsGroup({ title, label, className = '', children }: {
  title?: string;
  label?: string;
  className?: string;
  children: ReactNode;
}) {
  const id = useId();
  return <section className={`settings-group settings-preferences ${className}`.trim()}
    aria-labelledby={title ? id : undefined} aria-label={label}>
    {title && <h3 className="settings-card__title" id={id}>{title}</h3>}
    <div className="settings-card settings-card__body">{children}</div>
  </section>;
}
