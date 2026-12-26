import { bundledSkills } from '@achbit/protocol';
import type { RunRuntimeSnapshot, SessionEvent, SkillReference, WorkspaceBindingDisplay } from '@achbit/protocol';
import { modelContextEvents } from './modelContext.js';
import { workspaceHandleMap } from './providerToolCodec.js';
import type { ContextMessageContribution } from './plugins.js';

const bundledSkillUris = new Set(Object.keys(bundledSkills).map(id => 'plugin://' + id + '@builtin'));

/** Addresses from message attachments are not automatic discovery roots. */
export function skillScopeInputs(events: readonly SessionEvent[], sources: readonly WorkspaceBindingDisplay[]) {
  const roots = new Set(sources.map(b => b.workspaceId));
  const inputs = new Set(events.flatMap(e => e.type === 'input.accepted' || e.type === 'input.queued' ? [e.payload.commandId] : []));
  for (const e of events) {
    if (e.type === 'session.directory-index.attached' && !inputs.has(e.payload.commandId)) roots.add(e.payload.workspaceBinding.workspaceId);
    if (e.type === 'session.directory-index.detached') roots.delete(e.payload.workspaceId);
  }
  const visible = modelContextEvents(events);
  const successful = new Set(visible.flatMap(e => {
    if (e.type !== 'tool.completed' || e.payload.record.toolName !== 'fs.read' || e.payload.record.outcome !== 'completed'
      || e.payload.record.preparedEffect.origin !== 'coreBuiltin' || !roots.has(e.payload.record.preparedEffect.workspaceId ?? '')) return [];
    const out: unknown = e.payload.record.output;
    // Image receipts carry a Reader address, not a new Skill discovery scope.
    if (out && typeof out === 'object' && 'content' in out && Array.isArray(out.content)) return [];
    return out && typeof out === 'object' && 'verifiedProjectPath' in out && typeof out.verifiedProjectPath === 'string' ? [e.callId] : [];
  }));
  // The settled Provider turn supplies native call order, independently of I/O completion order.
  let calls: string[] = [];
  for (let i = visible.length - 1; i >= 0; i--) {
    const e = visible[i]!;
    if (e.type !== 'provider.turn.settled' || e.payload.purpose !== 'agent' || e.payload.outcome !== 'completed') continue;
    calls = e.payload.orderedCallIds.filter(id => successful.has(id));
    if (calls.length) break;
  }
  const referenced = new Set<string>();
  for (const e of visible) {
    if (e.type !== 'tool.completed' || e.payload.record.toolName !== 'plugin.search' || e.payload.record.outcome !== 'completed'
      || e.payload.record.preparedEffect.origin !== 'coreBuiltin') continue;
    const output: unknown = e.payload.record.output;
    if (!output || typeof output !== 'object' || !('plugins' in output) || !Array.isArray(output.plugins)) continue;
    for (const item of output.plugins) if (typeof item?.uri === 'string' && (item.uri.endsWith('@skill') || bundledSkillUris.has(item.uri))) referenced.add(item.uri);
  }
  return { skillSourceBindingIds: [...roots], skillReadCallIds: calls, ...(referenced.size ? {encounteredSkillUris: [...referenced]} : {}) };
}

export const skillLabel = 'Skill references:';
const legacySkillLabel = 'Skill references (choose by summary; open an entry as needed):';
export function discovered(e: SessionEvent): SkillReference[] | undefined {
  if (e.type === 'run.started') return e.payload.runtimeSnapshot.skillReferences;
  if (e.type === 'run.tools.prepared' || e.type === 'run.host.rebound') return e.payload.toolView.skillReferences;
  return undefined;
}

export interface SkillSurface { files: boolean; activate: boolean; bindings: readonly WorkspaceBindingDisplay[]; refs: readonly SkillReference[] }
export type DisplayRef = {displayName:string;shortDescription:string;path?:string;workspace?:string;uri?:string};
export function displayRefs(refs: readonly SkillReference[], surface: SkillSurface): DisplayRef[] {
  const handles = workspaceHandleMap(surface.bindings);
  return refs.flatMap(ref => {
    const address = ref.workspaceId && handles.get(ref.workspaceId);
    const base = { displayName: ref.displayName, shortDescription: ref.shortDescription };
    if (ref.workspaceId) return ref.path && address && surface.files ? [{...base, path:ref.path,
      ...(address === 'primary' ? {} : {workspace:address})} as DisplayRef] : [];
    return surface.activate && surface.files ? [{...base,uri:ref.uri}] : [];
  });
}
export function skillText(refs: readonly DisplayRef[]): string {
  return refs.length ? `${skillLabel}\n${JSON.stringify(refs)}` : '';
}
/** Session-owned presentation only. Never parse a model summary as a discovery source. */
export function displayedKeys(content:string): string[] {
  if (!content.startsWith(skillLabel+'\n') && !content.startsWith(legacySkillLabel+'\n')) return [];
  try { const refs = JSON.parse(content.split('\n')[1]!); return Array.isArray(refs) ? refs.map(r=>JSON.stringify(r)) : []; } catch { return []; }
}

/**
 * A saved reminder records what was visible then. Project only reachable addresses now,
 * once at their latest position across retained discoveries and segmented summaries.
 * Never parse a user's text, a model's summary body or tool output as a Skill catalog.
 */
export function scopeSkillReminders(views: ContextMessageContribution[], surface: SkillSurface): void {
  let visible: Map<string, DisplayRef> | undefined;
  for (let i = views.length - 1; i >= 0; i--) {
    const view = views[i]!;
    if (view.contributionKind !== 'contextProviders') continue;
    const checkpoint = view.contributionId.startsWith('context-checkpoint:');
    if (!checkpoint && !view.contributionId.startsWith('skill-references:')) continue;
    const content = view.message.content;
    const keys = displayedKeys(content);
    if (!keys.length) continue;
    visible ??= new Map(displayRefs(surface.refs, surface).map(ref => [JSON.stringify(ref), ref]));
    const refs: DisplayRef[] = [];
    for (const key of keys) {
      const ref = visible.get(key);
      if (ref) refs.push(ref);
      visible.delete(key);
    }
    const boundary = checkpoint ? content.indexOf('\n\n') : -1;
    const suffix = boundary < 0 ? '' : content.slice(boundary + 2);
    const next = [skillText(refs), suffix].filter(Boolean).join('\n\n');
    if (!next) views.splice(i, 1);
    else if (next !== content) views[i] = { ...view, message: { ...view.message, content: next } };
  }
}

function identity(ref: SkillReference) {
  return JSON.stringify([ref.uri, ref.workspaceId, ref.path, ref.shortDescription, ref.displayName]);
}

export function scopedCheckpoint(events: readonly SessionEvent[], through: number, surface?: SkillSurface): string {
  if (!surface) return '';
  const known = new Set<string>();
  for (const e of events) {
    if (e.sequence > through) break;
    for (const ref of discovered(e) ?? []) known.add(identity(ref));
  }
  return skillText(displayRefs(surface.refs.filter(r => known.has(identity(r))),surface));
}
/** Append only new or re-entered addresses. A historical mention in an inactive sibling is not a current reminder. */
export function appendSkillReferences(result: ContextMessageContribution[], events: readonly SessionEvent[], surface: SkillSurface,
  fixed: ReadonlyMap<string, unknown>): void {
  const sourceIndex = events.findLastIndex(e => discovered(e) !== undefined);
  const source = events[sourceIndex];
  if (!source || !surface.files || !surface.refs.length || !discovered(source)?.length) return;
  const contributionId = `skill-references:${source.eventId}`;
  if (fixed.has(contributionId)) return;
  // Handle explicit user selections at their original location; the checkpoint still has their facts.
  const explicitlySelected = new Set(source.type === 'run.started' ? source.payload.runtimeSnapshot.selectedPlugins.plugins.map(p => p.uri as string) : []);
  const previous = events.slice(0, sourceIndex).findLast(e => discovered(e) !== undefined);
  const prior = new Set(previous ? (discovered(previous) ?? []).map(identity) : []);
  const current = new Set(surface.refs.map(identity));
  const visible = new Set(result.flatMap(c => c.contributionKind === 'contextProviders' ? displayedKeys(c.message.content) : []));
  const searches = new Set(events.flatMap(e => e.type === 'tool.completed' && e.payload.record.outcome === 'completed'
    && e.payload.record.toolName === 'plugin.search' && e.payload.record.preparedEffect.origin === 'coreBuiltin' ? [e.callId] : []));
  const knownViaTool = new Set<string>();
  for (const c of result) {
    if (c.message.role !== 'tool' || !c.message.toolCallId || !searches.has(c.message.toolCallId)) continue;
    try {
      const items = JSON.parse(c.message.content).plugins;
      if (Array.isArray(items)) for (const p of items) knownViaTool.add(JSON.stringify([p.uri,p.displayName,p.shortDescription]));
    } catch { /* Non-structured historical tools do not establish a search result. */ }
  }
  const refs = (discovered(source) ?? []).filter(r => current.has(identity(r)));
  const batch: DisplayRef[] = [];
  for (const ref of refs) {
    const [shown] = displayRefs([ref], surface);
    if (!shown || explicitlySelected.has(ref.uri) || (visible.has(JSON.stringify(shown)) && prior.has(identity(ref)))) continue;
    // A prepared direct path adds a useful address even when search previously returned only a URI.
    if (shown.uri && knownViaTool.has(JSON.stringify([ref.uri,ref.displayName,ref.shortDescription]))) continue;
    if (batch.length >= 12 || Buffer.byteLength(skillText([...batch, shown])) > 4096) break;
    batch.push(shown);
  }
  if (!batch.length) return;
  const entry: ContextMessageContribution = {contributionId, contributionKind:'contextProviders', label:'Skill references',
    sourceSequence:source.sequence, message:{role:'user', content:skillText(batch)}};
  const first = source.type === 'run.started' ? result.findIndex(c => c.contributionId === `message:${source.payload.inputMessageId}`) : -1;
  if (first >= 0 && !fixed.has(result[first]!.contributionId)) result.splice(first, 0, entry);
  else result.push(entry);
}

export function skillSurface(runtime:RunRuntimeSnapshot, tools:RunRuntimeSnapshot['tools'], controls:readonly {name:string}[], bindings:readonly WorkspaceBindingDisplay[]): SkillSurface {
  return {files:tools.some(t=>t.origin==='coreBuiltin' && t.availability==='callable' && ['fs.read','bash','powershell'].includes(t.name)),
    activate:controls.some(t=>t.name==='plugin.activate'),bindings,refs:runtime.skillReferences ?? []};
}
