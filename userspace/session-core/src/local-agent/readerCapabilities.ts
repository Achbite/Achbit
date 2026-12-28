import { isPluginSetup } from './pluginSetup.js';
import capabilities from './pluginCapabilities.json' with { type: 'json' };
import { permissionPolicyConstraints, type AgentRecipe, type PluginUri } from '@achbit/protocol';
import type { ContextCompositionTool, RunRuntimeSnapshot } from '@achbit/protocol';
import { isRecord } from './controls/validation.js';
import type { JournalReplay } from './context/journalIndex.js';

// Only shipped capability metadata can propose link bindings. Marketplace text
// cannot supply an origin or a regular expression.
const linkRules = capabilities.flatMap(({ uri, links }) => links
  ? [{ ...links, uri: uri as PluginUri, path: new RegExp(links.path, 'u') }] : []);

/** Optional reader selections go through the same enabled-catalog admission as inherited selections. */
export function linkedReaderUris(text: string, recipe: AgentRecipe): PluginUri[] {
  if (recipe.tools?.plugins === false || recipe.workspaceSandbox?.requireIsolatedProcesses) return [];
  const policy = permissionPolicyConstraints(recipe.permissionPolicy);
  if (!policy.allowHostExecution || !policy.allowExternalTools) return [];
  return matchLinks(text);
}

function matchLinks(text: string): PluginUri[] {
  const found = new Set<PluginUri>();
  for (const match of text.matchAll(/https?:\/\/[^\s<>"'\u0060，。！？；）】]+/giu)) {
    let url: URL;
    try { url = new URL(match[0].replace(/[).,;\]]+$/u, '')); } catch { continue; }
    if (url.username || url.password || url.port) continue;
    const path = url.pathname.replace(/\/$/u, '');
    for (const rule of linkRules) {
      if (rule.protocols.includes(url.protocol) && rule.hosts.includes(url.hostname) && rule.path.test(path)) {
        found.add(rule.uri);
      }
    }
  }
  return [...found];
}

// Filename mentions are hints for reading, never bindings or evidence that a file exists.
const readerExtensions = new Set(capabilities.flatMap(c => c.reader?.fileExtensions ?? []));

function localSuffixes(text: string): Set<string> {
  const extensions = new Set<string>();
  for (const [token] of text.matchAll(/[^\s<>"'\u0060()\[\]{},，。！？；（）【】“”‘’《》「」]+/gu)) {
    if (token.includes('://') || token.startsWith('//')) continue;
    const file = token.slice(Math.max(token.lastIndexOf('/'), token.lastIndexOf('\\')) + 1).replace(/[.!?;:]{1,3}$/u, '');
    const dot = file.lastIndexOf('.');
    if (dot <= 0) continue;
    const suffix = file.slice(dot + 1).toLowerCase();
    // In Chinese, the next word can follow the extension without a space.
    const extension = readerExtensions.has(suffix) ? suffix : suffix.split(/\p{Script=Han}/u, 1)[0];
    if (extension && readerExtensions.has(extension)) extensions.add(extension);
  }
  return extensions;
}

/** A frozen result is evidence about the previous observation, never a fresh read or an access grant. */
function visibleReader(replay: JournalReplay, tools: readonly ContextCompositionTool[]) {
  // An obsolete tool name can survive text-only follow-ups. Never look back past another tool or workspace.
  const latest = replay.retained.findLast(item => item.message.role === 'user' || item.message.role === 'tool'
    || item.contributionKind === 'workspaceBindings');
  const last = latest?.message.role === 'user' ? replay.retained.findLast(item => item.message.role === 'tool'
    || item.contributionKind === 'workspaceBindings') : latest;
  if (last?.message.role !== 'tool' || last.message.toolOutcome !== 'completed' || !last.message.content
    || last.contributionId !== `tool-result:${last.message.toolCallId}`) return;
  const event = replay.events.findLast(item => item.sequence === last.sourceSequence);
  if (event?.type !== 'tool.completed' || event.callId !== last.message.toolCallId) return;
  const { record } = event.payload;
  if (record.outcome !== 'completed' || record.preparedEffect.origin !== 'extension') return;
  const capability = capabilities.find(c => c.reader?.operation === record.toolName);
  if (!capability?.reader) return;
  const { uri, reader } = capability;
  const callable = tools.some(t => t.origin === 'extension' && t.availability === 'callable'
    && t.pluginUri === uri && t.canonicalName === record.toolName);
  if (callable && last !== latest) return;
  const source = replay.events.findLast(item => item.type === 'context.composed' && item.runId === event.runId
    && item.payload.purpose === 'agent' && item.sequence < event.sequence
    && item.payload.kernelCatalogSnapshotRef === record.kernelCatalogSnapshotRef);
  if (source?.type !== 'context.composed' || !source.payload.tools.some(t => t.origin === 'extension'
    && t.pluginUri === uri && t.canonicalName === record.toolName && t.availability === 'callable')) return;
  return { uri, format: reader.format, query: reader.query, callable };
}

/** Attach a route to the originating input, so later tool views cannot rewrite it. */
export function readerGuidance(text: string, media: readonly string[], runtime: RunRuntimeSnapshot,
  tools: readonly ContextCompositionTool[], hasReferences = false, history?: JournalReplay): string {
  if (runtime.toolSelection?.plugins === false || !tools.length) return '';
  const composition = runtime.environment.agentComposition;
  if (isRecord(composition) && isRecord(composition.policyConstraints)
    && (composition.policyConstraints.allowExternalTools === false || composition.policyConstraints.allowHostExecution === false)) return '';
  const links = text.includes('://') ? matchLinks(text) : [];
  const suffixes = !hasReferences && text.includes('.') ? localSuffixes(text) : undefined;
  const previous = history && !hasReferences && !media.length ? visibleReader(history, tools) : undefined;
  const reuse = 'Reuse visible reader evidence only for the same source and version. Read missing ranges only. Refresh on recheck, changed source or uncertain freshness. Never infer omitted content.';
  const implicit = !media.length && !links.length && !suffixes?.size;
  if (implicit && (!previous || text.includes('://'))) return '';
  if (implicit && previous?.callable) return reuse;
  const available = tools.filter(t => t.availability === 'callable');
  const search = available.find(t => t.origin === 'coreBuiltin' && t.canonicalName === 'plugin.search');
  const activate = available.some(t => t.origin === 'sessionControl' && t.canonicalName === 'plugin.activate');
  if (implicit && previous) {
    if (!search || !activate) return '';
    return `${reuse} The earlier ${previous.format} reader is no longer callable. Ignore its old tool instructions. Only if a fresh read or more evidence from the earlier source is needed, use a matching callable reader or call ${search.wireName} once with query "${previous.query}". Do not probe via shell, scan files or write a substitute.`;
  }
  const setup = available.some(t => t.origin === 'coreBuiltin' && isPluginSetup(t.canonicalName));
  const notes: string[] = [];
  let discover = false;
  for (const capability of capabilities) {
    const { reader, uri } = capability;
    if (!reader) continue;
    const { operation, query, format, mediaType } = reader;
    const attached = mediaType && media.includes(mediaType) && !runtime.provider.fileInputMediaTypes?.includes(mediaType);
    const mentioned = reader.fileExtensions?.some(ext => suffixes?.has(ext));
    if (!attached && !mentioned && !links.includes(uri as PluginUri)) continue;
    const task = mentioned ? `If reading an existing file in ${format} format` : `For ${format} reading`;
    const active = available.find(t => t.origin === 'extension' && t.pluginUri === uri && t.canonicalName === operation);
    if (active) {
      if (previous?.uri === uri) notes.push(reuse, `${task}, use ${active.wireName} only if more evidence is needed.`);
      else notes.push(`${task}, use ${active.wireName} directly.`);
      continue;
    }
    const required = capability.operations && Object.entries(capability.operations).find(([, aliases]) => aliases.includes(query))?.[0];
    if (runtime.selectedPlugins.plugins.some(plugin => plugin.capabilityRefs.some(ref =>
      required ? ref === required : capability.capabilities.includes(ref))
      && available.some(tool => tool.origin === 'extension' && tool.pluginUri === plugin.uri))) {
      notes.push(`${task}, use the selected reader if it fits.`);
      continue;
    }
    if (!search || !activate) continue;
    notes.push(`${task}, first call ${search.wireName} with query "${query}" exactly.`);
    discover = true;
  }
  if (notes.length && suffixes?.size) notes.push('For output filenames only, skip reader lookup and reader setup.');
  if (notes.length) {
    notes.push('Honor explicit metadata and directory requests. For content questions about a supplied source, use the content view without preliminary metadata or directory probes. Use a returned index to pick the matching section, table or page locator. Verify in the text. Use one locator type. Set both bounds the same for a single page. Keep distant ranges separate. Copy continuation-only fields from results. If truncated, resume at the first incomplete position when given, narrow the range and report persistent gaps. For whole documents follow all continuations.');
  }
  if (discover) {
    notes.push('Skip parallel shell probes, file scans and creation guides. Read the supplied path or link.');
    if (setup) notes.push('For a required reader use the official setup offer without searching again, even at zero matches. Ask only via its approval card. Respect refusal.');
  }
  return notes.join(' ');
}
