import type { EffectPreview, JsonObject } from '@achbit/protocol';
import { DisclosureSummary } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import { nativePlugins, type NativeId } from '../../services/managedNative';
import { isRecord } from '../../services/local-agent/shape';
import { computerActivitySummary } from './ComputerActivity';

const text = (value: unknown) => typeof value === 'string' ? value : '';

function containerName(request: JsonObject, target: JsonObject) {
  return text(target.name).replace(/^\//, '') || text(request.container);
}

// Kernel prints Input in struct order and the target as a JSON map. Replace
// only that pair, leaving any additional warning and the original record intact.
function containerSummary(summary: string, request: JsonObject, target: JsonObject, language: UiLanguage) {
  const name = containerName(request, target);
  let action: string;
  if (request.action === 'exec' && name && typeof request.command === 'string') {
    action = t(language, 'agent.approval.containerExec', { name, command: request.command });
  } else if (request.action === 'create' && typeof request.image === 'string') {
    action = t(language, 'agent.approval.containerCreate', { image: request.image });
    if (request.network === 'none') action += ' · ' + t(language, 'agent.approval.offline');
  } else if (request.action === 'inspect' && name) {
    action = t(language, 'agent.approval.containerInspect', { name });
  } else return summary;
  const fields = ['action', 'container', 'image', 'network', 'command', 'cwd', 'timeout', 'reason'];
  const original = JSON.stringify(request, fields, 2) + '\n' + JSON.stringify(target, null, 2);
  return summary.replace(original, () => [action, text(request.reason)].filter(Boolean).join('\n'));
}

function capacitySummary(preview: EffectPreview, language: UiLanguage) {
  const capacity = preview.reviewPolicy?.capacity;
  const reason = preview.operation?.arguments.requestCapacity;
  if (!isRecord(capacity) || !Array.isArray(capacity.needs) || typeof reason !== 'string') return;
  const usage: string[] = [], limits: string[] = [];
  for (const need of capacity.needs) {
    if (!isRecord(need) || !['concurrentTasks', 'openMembers', 'callsThisRun'].includes(text(need.resource))) return;
    const { resource, used, limit, requested } = need;
    usage.push(resource + ': ' + used + '/' + limit + ' → ' + requested);
    limits.push(t(language, 'agent.approval.' + resource) + ' · ' + limit + ' → ' + requested);
  }
  if (preview.summary === 'Subagent capacity · ' + usage.join('; ') + '\n' + reason) return [...limits, reason].join('\n');
}

function computerAction(toolName: string, args: JsonObject, language: UiLanguage) {
  const action = text(args.operation) || text(args.action) || toolName.split('.')[1];
  if (action === 'listApps') return t(language, 'agent.approval.listApps');
  const summary = computerActivitySummary({ action, input: { ...args, previewId: undefined } }, language);
  if (toolName !== 'computer.control') return summary;
  const parts = [summary];
  if (args.display === 'primary') parts.push(t(language, 'agent.approval.primaryDisplay'));
  if (typeof args.windowId === 'number') parts.push(t(language, 'agent.approval.window', { 0: String(args.windowId) }));
  if (action === 'observe') {
    if (args.mode === 'background' || args.mode === 'foreground') parts.push(t(language, 'agent.approval.' + args.mode));
    if (args.observationType === 'pixels' || args.includeScreenshot === true) parts.push(t(language, 'agent.approval.withScreenshot'));
    // The controlling GUI can run on a different OS than the execution Host.
    else if (args.includeScreenshot === undefined) parts.push(t(language, 'agent.approval.windowsScreenshot'));
  }
  if (args.coordinateSpace === 'imagePixels' || args.coordinateSpace === 'windowPoints') {
    parts.push(t(language, 'agent.approval.' + args.coordinateSpace));
  }
  return parts.join(' · ');
}

function serviceCommand(args: JsonObject) {
  const argv = [args.command, ...(Array.isArray(args.args) ? args.args : [])];
  return argv.map(arg => /^[\w@%+=:,./-]+$/.test(arg) ? arg : JSON.stringify(arg)).join(' ');
}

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
  if (toolName === 'container' && isRecord(args.request) && isRecord(args.target))
    return containerSummary(preview.summary, args.request, args.target, language);
  if (toolName === 'agent' && preview.reviewPolicy?.subject === 'subagentCapacity')
    return capacitySummary(preview, language);
  const service = toolName === 'browser.service' && args.action === 'start';
  const shell = toolName === 'bash' || toolName === 'powershell';
  const target = shell ? args.command : preview.logicalTargets.join(', ');
  if (typeof target !== 'string') return;
  const format = (locale: UiLanguage) => {
    const action = service
      ? t(locale, 'agent.approval.runService', {
          0: JSON.stringify(args.command), 1: JSON.stringify(args.args ?? null), 2: JSON.stringify(args.directory),
        })
      : t(locale, target ? 'agent.approval.runTarget' : 'agent.approval.runTool', { 0: toolName, 1: target });
    if (!service && op.executionScope !== 'host') return action;
    const reason = typeof args.requestHostPermission === 'string' ? '\n' + args.requestHostPermission : '';
    return t(locale, 'agent.approval.asHost', { 0: action }) + reason;
  };
  if (preview.summary !== format('en-US') && preview.summary !== format('zh-CN')) return;
  if (service) {
    return [t(language, 'agent.approval.startPreview'), serviceCommand(args), text(args.requestHostPermission)].filter(Boolean).join('\n');
  }
  if (toolName === 'browser.service') return t(language, args.action === 'stop' ? 'agent.approval.serviceStop' : 'agent.approval.serviceStatus');
  if (toolName === 'computer.control' || toolName.startsWith('browser.')) {
    return [computerAction(toolName, args, language), text(args.app) || text(args.filePath)].filter(Boolean).join(' · ');
  }
  return format(language);
}

// A logical target can be just the server and tool name. Project only
// decision fields, never arbitrary input objects, file contents or credentials.
const decisionFields = new Map([
  ['action', 'operation'], ['operation', 'operation'], ['method', 'method'], ['mode', 'mode'],
  ['dryRun', 'dryRun'], ['dry_run', 'dryRun'], ['recipient', 'recipient'], ['recipients', 'recipient'],
  ['to', 'recipient'], ['channel', 'channel'], ['target', 'targets'], ['destination', 'destination'],
  ['resource', 'resource'],
]);
const detailFields = new Set(['title', 'body', 'text', 'query', 'command', 'directory', 'path', 'url', 'requestHostPermission']);

function externalFacts(preview: EffectPreview, language: UiLanguage) {
  const facts: { label: string; value: string }[] = [];
  if (!preview.operation || !preview.effects?.includes('external')) return facts;
  const tool = preview.operation.toolName;
  // These operations already have dedicated approval views.
  if (tool === 'computer.control' || tool === 'container' || tool.startsWith('browser.') || tool.startsWith('github.')
    || tool === 'plugin.install' || tool === 'plugin.enable') return facts;
  let hidden = false;
  for (const [key, value] of Object.entries(preview.operation.arguments)) {
    if (detailFields.has(key)) continue;
    const label = decisionFields.get(key);
    const values = Array.isArray(value) ? value : [value];
    if (!label || !values.length || values.length > 10 || !values.every(item =>
      typeof item === 'boolean' || typeof item === 'number' ||
      (typeof item === 'string' && item.trim() && item.length <= 256 &&
        !/[\p{Cc}\p{Cf}]|:\/\/|[?=&]|\b(?:basic|bearer)\s|\b(?:sk-|gh[pousr]_|github_pat_)/iu.test(item)))) {
      hidden = true;
      continue;
    }
    const content = values.map(item => typeof item === 'boolean'
      ? t(language, item ? 'agent.approval.on' : 'agent.approval.off') : String(item)).join(', ');
    facts.push({ label: 'agent.approval.' + label, value: content });
  }
  if (hidden) facts.push({ label: 'agent.approval.parameters', value: t(language, 'agent.approval.hiddenArguments') });
  return facts;
}

export function approvalSummary(preview: EffectPreview, language: UiLanguage): string {
  const facts = externalFacts(preview, language).map(row => t(language, row.label) + ' · ' + row.value);
  return [standardSummary(preview, language) ?? preview.summary, ...facts].join('\n');
}

export function hasApprovalDetails(preview: EffectPreview): boolean {
  return Boolean(preview.operation || preview.authorizationContext?.workspaceRoot || preview.fileAccess?.read.length || preview.fileAccess?.write.length
    || preview.effects.length || preview.logicalTargets.length);
}

type AddField = (label: string, value: unknown, wide?: boolean, hint?: string) => void;

function containerFields(request: JsonObject, target: JsonObject, language: UiLanguage, add: AddField) {
  const create = isRecord(target.create) ? target.create : undefined;
  const network = create?.network ?? target.networkMode ?? request.network;
  add('agent.approval.container', containerName(request, target));
  add('agent.approval.image', request.image);
  add('agent.approval.network', network === 'none' ? t(language, 'agent.approval.disabled') : network);
  add('agent.approval.runAs', target.user);
  add('agent.approval.privileged', target.privileged);
  if (Array.isArray(target.capAdd)) add('agent.approval.capabilities', target.capAdd.map(text).join(', '), true);
  if (Array.isArray(target.devices)) for (const device of target.devices.filter(isRecord)) {
    add('agent.approval.devices', [device.PathOnHost, device.PathInContainer].map(text).filter(Boolean).join(' → '), true);
  }
  const mounts = create ? [
    { Source: create.project, Destination: '/project', RW: false },
    { Source: t(language, 'agent.approval.temporaryFiles'), Destination: '/work', RW: true },
  ] : Array.isArray(target.mounts) ? target.mounts.filter(isRecord) : [];
  for (const mount of mounts) {
    const path = [mount.Source, mount.Destination].map(text).filter(Boolean).join(' → ');
    const access = t(language, mount.RW ? 'agent.approval.readWrite' : 'agent.approval.readOnly');
    add('agent.approval.mount', path + ' · ' + access, true);
  }
}

function githubFields(args: JsonObject, toolName: string, add: AddField) {
  add('agent.approval.account', text(args.account) && '@' + args.account);
  add('agent.approval.repo', text(args.repository) + (typeof args.number === 'number' ? ' #' + args.number : ''));
  add('agent.approval.ref', args.ref);
  add('agent.approval.head', args.head);
  add('agent.approval.base', args.base);
  add('agent.approval.commit', args.headSha, true);
  add('agent.approval.draft', args.draft ?? (toolName === 'github.pr.create' ? true : undefined));
  add('agent.approval.state', args.state);
  add('agent.approval.event', args.event);
  add('agent.approval.merge', args.method);
  add('agent.approval.deletion', args.allowBranchDeletion);
}

const effectLabels = {
  process: 'agent.approval.process', network: 'agent.permission.networkRead', external: 'agent.approval.external',
  workspaceRead: 'agent.approval.readFiles', workspaceMutation: 'agent.approval.changeFiles', localRead: 'agent.approval.localRead',
};

export function ApprovalOperationDetails({ preview, language, inline = false, readOnly = false }: {
  preview: EffectPreview; language: UiLanguage; inline?: boolean; readOnly?: boolean;
}) {
  if (!readOnly && !hasApprovalDetails(preview)) return null;
  const operation = preview.operation;
  const tool = operation?.toolName ?? '';
  const args = operation?.arguments ?? {};
  const standard = standardSummary(preview, language);
  const githubConnection = preview.reviewPolicy?.githubConnection === true;
  const summary = (readOnly && githubConnection ? undefined : standard) ?? preview.summary;
  const rows: { label: string; value: string; wide: boolean; hint?: string }[] = [];
  const add: AddField = (label, value, wide = false, hint) => {
    if (typeof value === 'boolean') value = t(language, value ? 'agent.approval.on' : 'agent.approval.off');
    if (typeof value === 'string' && value) rows.push({ label: t(language, label), value, wide, hint });
  };

  for (const fact of externalFacts(preview, language)) add(fact.label, fact.value);
  const service = tool === 'browser.service' && args.action === 'start';
  const scope = service ? 'host' : operation?.executionScope;
  if (scope) add('agent.tool.shell.environment', scope === 'host' ? t(language, 'agent.approval.host')
    : scope === 'workspace' ? t(language, 'workspace.title') : scope, false, scope);
  const request = tool === 'container' && isRecord(args.request) ? args.request : undefined;
  const command = service ? serviceCommand(args) : text(request?.command ?? args.command);
  const reason = text(request?.reason ?? args.requestHostPermission);
  if (command && (!inline || !summary.includes(command))) add('agent.tool.shell.command', command, true);
  if (reason && !summary.includes(reason)) add('agent.approval.reason', reason, true);
  if (request && isRecord(args.target)) {
    add('agent.tool.shell.cwd', request.cwd);
    containerFields(request, args.target, language, add);
  } else {
    add('agent.tool.shell.cwd', args.directory ?? operation?.workspaceRoot ?? preview.authorizationContext?.workspaceRoot);
  }
  if (service) add('agent.approval.localUrl', args.url);
  if (tool.startsWith('github.')) githubFields(args, tool, add);
  if (tool === 'agent') add('agent.approval.task', args.task, true);
  if (tool === 'computer.control' || tool === 'browser.page') {
    add('agent.approval.operation', computerAction(tool, args, language), true);
    add('agent.approval.app', args.app);
    add('agent.approval.body', args.text, true);
  } else if (tool.startsWith('github.') || preview.effects.includes('external') || preview.effects.includes('network')) {
    add('agent.approval.title', args.title, true);
    add('agent.approval.body', args.body ?? args.text, true);
  }
  add('agent.approval.query', args.query, true);
  const targets = new Set(preview.logicalTargets.filter(target =>
    target !== '.' && target !== scope && !/^(browser|computer):/.test(target) && tool !== 'agent'));
  if (!service && typeof args.url === 'string') targets.add(args.url);
  if (typeof args.path === 'string') targets.add(args.path);
  for (const access of ['read', 'write'] as const) {
    const paths = preview.fileAccess?.[access] ?? [];
    for (const path of paths) targets.delete(path);
    add('agent.permission.file.' + access, paths.join('\n'), true);
  }
  add('agent.approval.targets', [...targets].filter(target => !summary.includes(target)).join('\n'), true);
  add('agent.approval.effects', preview.effects.map(effect => effectLabels[effect] ? t(language, effectLabels[effect]) : effect).join(' · '), true);

  const title = t(language, operation ? 'agent.approval.environment' : 'agent.approval.targetEffects');
  const data = rows.length > 0 && <dl className={operation ? 'local-agent__approval-arguments' : undefined}>
    {rows.map(({ label, value, wide, hint }, index) => <div key={index} className={wide ? 'local-agent__approval-wide' : undefined}>
      <dt>{label}</dt><dd title={hint}>{value}</dd>
    </div>)}
  </dl>;
  if (!inline) return data ? <details className="local-agent__decision-scope">
    <DisclosureSummary>{title}</DisclosureSummary>
    {data}
  </details> : null;
  return <section className="local-agent__approval-operation local-agent__decision-scope" aria-label={title}>
    <pre className="local-agent__decision-command"><code>{summary}</code></pre>
    {standard && !readOnly && githubConnection && <span>{t(language, 'agent.approval.githubConnection')}</span>}
    {data}
  </section>;
}
