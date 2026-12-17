import type { EffectPreview } from '@achbit/protocol';
import { DisclosureSummary } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';

// Never discard a custom warning or translate command text. Only the exact
// Kernel summary can be reconstructed safely from the structured operation.
export function approvalSummary(preview: EffectPreview, language: UiLanguage): string {
  const op = preview.operation;
  if (!op) return preview.summary;
  const { toolName, arguments: args } = op;
  const service = toolName === 'browser.service' && args.action === 'start';
  const shell = toolName === 'bash' || toolName === 'powershell';
  const target = shell ? args.command : preview.logicalTargets.join(', ');
  if (typeof target !== 'string') return preview.summary;
  const format = (locale: UiLanguage) => {
    const action = service
      ? t(locale, 'agent.approval.runService', {
          0: JSON.stringify(args.command), 1: JSON.stringify(args.args), 2: JSON.stringify(args.directory),
        })
      : t(locale, target ? 'agent.approval.runTarget' : 'agent.approval.runTool', { 0: toolName, 1: target });
    if (!service && op.executionScope !== 'host') return action;
    const reason = typeof args.requestHostPermission === 'string' ? '\n' + args.requestHostPermission : '';
    return t(locale, 'agent.approval.asHost', { 0: action }) + reason;
  };
  const other = language === 'zh-CN' ? 'en-US' : 'zh-CN';
  return preview.summary === format(other) ? format(language) : preview.summary;
}

export function ApprovalOperationDetails({ preview, language }: { preview: EffectPreview; language: UiLanguage }) {
  const operation = preview.operation;
  const workspace = operation?.workspaceRoot ?? preview.authorizationContext?.workspaceRoot;
  if (!operation && !preview.fileAccess && !preview.effects.length && !preview.logicalTargets.length) return null;
  return <details className="local-agent__decision-scope">
    <DisclosureSummary>{t(language, 'agent.approval.operation')}</DisclosureSummary>
    <dl>
      {operation && <><dt>{t(language, 'agent.tool.detail.operation')}</dt><dd><code>{operation.toolName}</code></dd></>}
      {typeof workspace === 'string' && <><dt>{t(language, 'agent.tool.shell.cwd')}</dt><dd><code>{workspace}</code></dd></>}
      {operation?.executionScope && <><dt>{t(language, 'agent.approval.executionScope')}</dt><dd><code>{operation.executionScope}</code></dd></>}
      {operation && <><dt>{t(language, 'agent.approval.arguments')}</dt><dd><pre><code>{JSON.stringify(operation.arguments, null, 2)}</code></pre></dd></>}
      {(['read', 'write'] as const).map(access => (preview.fileAccess?.[access].length ?? 0) > 0 && <div key={access}>
        <dt>{t(language, `agent.permission.file.${access}`)}</dt>
        <dd>{preview.fileAccess![access].map(path => <code key={path} title={path}>{path}</code>)}</dd>
      </div>)}
      {preview.effects.length > 0 && <div><dt>{t(language, 'agent.approval.effects')}</dt><dd>{preview.effects.map(effect => <code key={effect} title={effect}>
          {effect === 'workspaceRead' ? t(language, 'agent.permission.workspaceRead') : effect}
        </code>)}</dd></div>}
      {preview.logicalTargets.length > 0 && <div><dt>{t(language, 'agent.approval.targets')}</dt><dd>{preview.logicalTargets.map(target => <code key={target}>{target}</code>)}</dd></div>}
    </dl>
  </details>;
}
