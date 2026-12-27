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

/** Attach a route to the originating input, so later tool views cannot rewrite it. */
export function readerGuidance(text: string, media: readonly string[], runtime: RunRuntimeSnapshot,
  tools: readonly ContextCompositionTool[]): string {
  if (runtime.toolSelection?.plugins === false || !tools.length) return '';
  const composition = runtime.environment.agentComposition;
  if (isRecord(composition) && isRecord(composition.policyConstraints)
    && (composition.policyConstraints.allowExternalTools === false || composition.policyConstraints.allowHostExecution === false)) return '';
  const links = text.includes('://') ? matchLinks(text) : [];
  if (!media.length && !links.length) return '';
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
    if (!attached && !links.includes(uri as PluginUri)) continue;
    const active = available.find(t => t.origin === 'extension' && t.pluginUri === uri && t.canonicalName === operation);
    if (active) {
      notes.push(`For ${format} reading, use ${active.wireName} directly.`);
      continue;
    }
    if (!search || !activate) continue;
    const required = capability.operations && Object.entries(capability.operations).find(([, aliases]) => aliases.includes(query))?.[0];
    if (runtime.selectedPlugins.plugins.some(plugin => plugin.capabilityRefs.some(ref =>
      required ? ref === required : capability.capabilities.includes(ref))
      && available.some(tool => tool.origin === 'extension' && tool.pluginUri === plugin.uri))) continue;
    notes.push(`For ${format} reading, first call ${search.wireName} with query "${query}" exactly.`);
    discover = true;
  }
  if (discover) {
    notes.push('Check for a reader before probing the shell, writing a parser or fetching a substitute. Document creation tools cannot replace readers.');
    if (setup) notes.push('If needed, use the official setup offer directly without searching again, even if the local result count is zero. Its approval card is the only question. Respect a refusal.');
  }
  return notes.join(' ');
}
