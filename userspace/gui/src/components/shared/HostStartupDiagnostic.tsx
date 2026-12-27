import { Button, DisclosureSummary } from '../../ui-components';
import type { HostStartupStatusV1 } from '../../services/runtimeAdapter';
import { t, type UiLanguage } from '../../i18n';
import QuitAchbitAction from '../settings-center/QuitAchbitAction';
import './hostStartupDiagnostic.css';

export function HostStartupDiagnostic({ status, workspaceError, runtimeError, language, onRetry, busy = false }: { status: HostStartupStatusV1 | null; workspaceError?: string | null; runtimeError?: string | null; language: UiLanguage; onRetry?: () => void; busy?: boolean }) {
  if (status?.phase === 'starting' && status.code === 'host_ssh_reconnecting') {
    return <div className="host-startup-diagnostic host-startup-diagnostic--reconnecting" role="status">
      {t(language, 'achbitGui.ssh.reconnecting')}
    </div>;
  }
  const failedStatus = status && ['failed', 'blocked'].includes(status.phase) ? status : null;
  const ssh = failedStatus?.stage === 'ssh';
  const disconnected = failedStatus?.code === 'host_ssh_disconnected';
  if (!failedStatus && !workspaceError && !runtimeError) return null;
  return <section className="host-startup-diagnostic" role="alert">
    <h3>{t(language, ssh ? (disconnected ? 'achbitGui.ssh.disconnectTitle' : 'achbitGui.ssh.failed') : failedStatus || runtimeError ? 'host.startup.failed' : 'workspace.error.load')}</h3>
    {failedStatus && <p>{disconnected ? t(language, 'achbitGui.ssh.disconnected') : failedStatus.code}</p>}
    <details open>
      <DisclosureSummary>{t(language, 'agent.tool.detail.error')}</DisclosureSummary>
      {failedStatus && <pre tabIndex={0}>{failedStatus.message}</pre>}
      {runtimeError && <pre tabIndex={0}>{runtimeError}</pre>}
      {workspaceError && <pre tabIndex={0}>{workspaceError}</pre>}
    </details>
    {failedStatus?.diagnosticRef && <div className="host-startup-diagnostic__log">
      <span>{t(language, 'host.startup.log')}</span><code>{failedStatus.diagnosticRef}</code>
    </div>}
    {failedStatus && <div className="host-startup-diagnostic__actions">
      {onRetry && <Button variant="primary" disabled={busy} onClick={onRetry}>
        {t(language, busy ? 'achbitGui.statusAction.starting' : disconnected ? 'achbitGui.ssh.reconnect' : 'achbitGui.statusAction.retry')}
      </Button>}
      {!ssh && !busy && <QuitAchbitAction language={language} />}
    </div>}
  </section>;
}
