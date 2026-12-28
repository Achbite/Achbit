import { isPluginSetup } from './pluginSetup.js';
import capabilities from './pluginCapabilities.json' with { type: 'json' };
import { permissionPolicyConstraints, type AgentRecipe, type PluginUri } from '@achbit/protocol';
import type { ContextCompositionTool, RunRuntimeSnapshot } from '@achbit/protocol';
import { isRecord } from './controls/validation.js';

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

/** Attach a route to the originating input, so later tool views cannot rewrite it. */
export function readerGuidance(text: string, media: readonly string[], runtime: RunRuntimeSnapshot,
  tools: readonly ContextCompositionTool[], hasReferences = false): string {
  if (runtime.toolSelection?.plugins === false || !tools.length) return '';
  const composition = runtime.environment.agentComposition;
  if (isRecord(composition) && isRecord(composition.policyConstraints)
    && (composition.policyConstraints.allowExternalTools === false || composition.policyConstraints.allowHostExecution === false)) return '';
  const links = text.includes('://') ? matchLinks(text) : [];
  const suffixes = !hasReferences && text.includes('.') ? localSuffixes(text) : undefined;
  if (!media.length && !links.length && !suffixes?.size) return '';
  const available = tools.filter(t => t.availability === 'callable');
  const search = available.find(t => t.origin === 'coreBuiltin' && t.canonicalName === 'plugin.search');
  const activate = available.some(t => t.origin === 'sessionControl' && t.canonicalName === 'plugin.activate');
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
      notes.push(`${task}, use ${active.wireName} directly.`);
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
    notes.push('Read content directly. Use one locator type and only relevant fields. Set both bounds to the same value for a single page in an inclusive range. Keep distant ranges separate. Copy continuation-only fields from results. Expand only for gaps. For whole documents follow continuations to completion.');
  }
  if (discover) {
    notes.push('For reading, make that lookup first, without parallel shell probes, file scans or creation guides. Use the reader with the supplied path or link.');
    if (setup) notes.push('Only for a required reader, use the official setup offer directly without searching again, even if the local result count is zero. Its approval card is the only question. Respect a refusal.');
  }
  return notes.join(' ');
}
