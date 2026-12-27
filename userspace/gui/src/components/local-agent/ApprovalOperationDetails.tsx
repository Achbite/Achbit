import type { EffectPreview } from '@achbit/protocol';
import { DisclosureSummary } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import { nativePlugins, type NativeId } from '../../services/managedNative';

export function pluginSetupSummary(preview: EffectPreview, language: UiLanguage) {
  const op = preview.operation;
  if (!op || (op.toolName !== 'plugin.install' && op.toolName !== 'plugin.enable')) return;
  const install = op.toolName === 'plugin.install';
  const id = op.arguments.registrationId;
  if (typeof id !== 'string' || !Object.hasOwn(nativePlugins, id) || Object.keys(op.arguments).length !== 1
    || op.executionScope || preview.effects.length !== 1 || preview.effects[0] !== 'external'
    || preview.authorizationScope || preview.authorizationScopes?.length || preview.authorizationContext) return;
  const target = (install ? 'official-market:' : 'official-plugin:') + id;
  if (preview.logicalTargets.length !== 1 || preview.logicalTargets[0] !== target
    || preview.summary !== t('en-US', 'agent.approval.runTarget', { 0: op.toolName, 1: target })) return;
  const name = t(language, 'plugins.builtin.' + nativePlugins[id as NativeId].slug + '.name');
  return t(language, install ? 'agent.approval.installPlugin' : 'agent.approval.enablePlugin', { 0: name });
}

// Never discard a custom warning or translate command text. Only the exact
// Kernel summary can be reconstructed safely from the structured operation.
function standardSummary(preview: EffectPreview, language: UiLanguage): string | undefined {
  const op = preview.operation;
  if (!op) return;
  const setup = pluginSetupSummary(preview, language);
  if (setup) return setup;
  const { toolName, arguments: args } = op;
  const service = toolName === 'browser.service' && args.action === 'start';
  const shell = toolName === 'bash' || toolName === 'powershell';
  const target = shell ? args.command : preview.logicalTargets.join(', ');
  if (typeof target !== 'string') return;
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
  if (preview.summary === format(other)) return format(language);
  if (preview.summary === format(language)) return preview.summary;
}

export function approvalSummary(preview: EffectPreview, language: UiLanguage): string {
  return standardSummary(preview, language) ?? preview.summary;
}

export function hasApprovalDetails(preview: EffectPreview): boolean {
  return Boolean(preview.operation || preview.authorizationContext?.workspaceRoot || preview.fileAccess?.read.length || preview.fileAccess?.write.length
    || preview.effects.length || preview.logicalTargets.length);
}

export function ApprovalOperationDetails({ preview, language, inline = false, readOnly = false }: {
  preview: EffectPreview; language: UiLanguage; inline?: boolean; readOnly?: boolean;
}) {
  const operation = preview.operation;
  const workspace = operation?.workspaceRoot ?? preview.authorizationContext?.workspaceRoot;
  if (!readOnly && !hasApprovalDetails(preview)) return null;
  const title = t(language, operation ? 'agent.approval.environment' : 'agent.approval.targetEffects');
  const scope = operation?.executionScope;
  const targets = preview.logicalTargets.filter(target => !inline || target !== scope);
  const data = <dl>
      {operation && <div><dt>{t(language, 'agent.tool.detail.operation')}</dt><dd><code>{operation.toolName}</code></dd></div>}
      {scope && <div><dt>{t(language, 'agent.approval.executionScope')}</dt><dd>{inline && scope === 'host' ? t(language, 'agent.approval.host') : <code>{scope}</code>}</dd></div>}
      {typeof workspace === 'string' && <div><dt>{t(language, 'agent.tool.shell.cwd')}</dt><dd><code>{workspace}</code></dd></div>}
      {operation && !inline && <div><dt>{t(language, 'agent.approval.arguments')}</dt><dd><pre><code>{JSON.stringify(operation.arguments, null, 2)}</code></pre></dd></div>}
      {(['read', 'write'] as const).map(access => (preview.fileAccess?.[access].length ?? 0) > 0 && <div key={access}>
        <dt>{t(language, `agent.permission.file.${access}`)}</dt>
        <dd>{preview.fileAccess![access].map(path => <code key={path} title={path}>{path}</code>)}</dd>
      </div>)}
      {preview.effects.length > 0 && <div><dt>{t(language, 'agent.approval.effects')}</dt><dd>{preview.effects.map(effect => <code key={effect} title={effect}>
          {effect === 'workspaceRead' ? t(language, 'agent.permission.workspaceRead')
            : inline && effect === 'network' ? t(language, 'agent.permission.networkRead')
            : inline && effect === 'process' ? t(language, 'agent.approval.process')
            : inline && effect === 'external' ? t(language, 'agent.permission.externalEffects') : effect}
        </code>)}</dd></div>}
      {targets.length > 0 && <div><dt>{t(language, 'agent.approval.targets')}</dt><dd>{targets.map(target => <code key={target}>{target}</code>)}</dd></div>}
    </dl>;
  if (!inline) return <details className="local-agent__decision-scope">
    <DisclosureSummary>{title}</DisclosureSummary>
    {data}
  </details>;
  const summary = readOnly ? undefined : standardSummary(preview, language);
  return <section className="local-agent__approval-operation local-agent__decision-scope" aria-label={title}>
    <pre className="local-agent__decision-command"><code>{summary ?? preview.summary}</code></pre>
    {summary && preview.reviewPolicy?.githubConnection === true && <span>{t(language, 'agent.approval.githubConnection')}</span>}
    {data}
    {operation && <details className="local-agent__approval-arguments">
      <DisclosureSummary>{t(language, 'agent.approval.rawArguments')}</DisclosureSummary>
      <pre><code>{JSON.stringify(operation.arguments, null, 2)}</code></pre>
    </details>}
  </section>;
}
