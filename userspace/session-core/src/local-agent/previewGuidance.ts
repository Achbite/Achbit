import { SESSION_CONTROL_ARTIFACT_PRESENT } from '@achbit/protocol';
import { artifactsFromRecord } from './projection/tools.js';
import type { ToolGuidanceContributor, ToolUsage } from './toolPromptContributions.js';

// Bind each hint to its own receipt. Never infer rendering from a tool returning HTML.
export const previewHandoff: ToolGuidanceContributor = ({ runtime, runId, tools, controls, events }) => {
  if (runtime.mode === 'minimal' || runtime.projectAssignment || runtime.dutyReadOnly || runtime.projectOpinion
    || !controls.some(tool => tool.name === SESSION_CONTROL_ARTIFACT_PRESENT)) return [];
  const canArchive = tools.some(tool => tool.origin === 'coreBuiltin' && tool.name === 'artifact.prepare' && tool.availability === 'callable');
  const start = events.findLastIndex(event => event.type === 'run.started' && event.runId === runId);
  const versions = new Set<string>();
  const hints: ToolUsage[] = [];
  for (let index = start + 1; index < events.length; index++) {
    const event = events[index];
    if (!('runId' in event) || event.runId !== runId) continue;
    if (event.type === 'artifacts.presented' && event.payload.items.some(item => versions.has(item.artifactId))) {
      hints.push({ toolName: SESSION_CONTROL_ARTIFACT_PRESENT, contributionId: `artifact-presentation:${event.callId}`,
        text: 'Delivery registered. An achbit-preview fence with just the URI embeds this version. Visual and interaction checks are separate.' });
      break;
    }
    if (event.type !== 'tool.completed') continue;
    const { record } = event.payload;
    if (record.outcome !== 'completed') continue;
    const contributionId = `tool-result:${event.callId}`;
    if (!hints.length && canArchive && record.preparedEffect.origin === 'coreBuiltin' && record.toolName === 'fs.write'
      && typeof record.input.path === 'string' && /\.html?$/iu.test(record.input.path)) {
      hints.push({ toolName: record.toolName, contributionId,
        text: 'HTML draft written. A finished version can be archived and presented inline.' });
    }
    if (record.toolName !== 'artifact.prepare' && record.toolName !== 'document.render') continue;
    for (const artifact of artifactsFromRecord(record)) {
      if (artifact.contentMode !== 'fixed' || artifact.contentType.split(';', 1)[0].trim().toLowerCase() !== 'text/html') continue;
      if (!versions.size) hints.push({ toolName: record.toolName, contributionId,
        text: 'HTML archived. This version is available for presentation.' });
      versions.add(artifact.artifactId);
    }
  }
  return hints;
};
