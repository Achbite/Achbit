import type { ReactNode } from 'react';

/** The workbench owns the permanent chrome; only the directory can fold or become a drawer. */
export default function AchbitNavigationBox({ resizeHandle, children, label, drawer }: {
  resizeHandle: ReactNode; children: ReactNode; label: string; drawer: boolean;
}) {
  return <aside className="achbit-gui-navigation-box" aria-label={label}>
    <div className="achbit-gui-navigation-body" data-native-overlay={drawer || undefined}>{children}</div>
    {resizeHandle}
  </aside>;
}
