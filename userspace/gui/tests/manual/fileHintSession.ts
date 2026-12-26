import type { SessionProjection } from '@achbit/protocol';
import type { ConversationHost } from '../../src/components/local-agent/ConversationHost';

/** Exercise the real tool group with two equally named files and a delayed first response. */
export function fileHintSession(base: SessionProjection, host: ConversationHost): SessionProjection {
  const runId = 'run:paths', name = '开发规划方案.md';
  const file = { workspaceId: 'project', path: 'src/services/hostTarget.ts', kind: 'modify' as const,
    before: { exists: true }, after: { exists: true } };
  const paths = ['技术方案/' + name, name, file.path];
  const log: string[] = [];
  Object.assign(window, { fileHintLog: log });
  const root = '/Users/demo/Desktop/Project/Achbit/Achbit-dev-main/';
  const options = new URLSearchParams(location.search);
  const offline = options.has('recordedPath');
  host.resources.resolveResourceReference = async (session, reference, signal, probe) => {
    if (session !== base.sessionId || !('workspaceId' in reference) || probe) throw Error('Unexpected path request');
    const id = reference.workspaceId;
    log.push(id);
    if (offline && id === 'attachment') return { kind: 'file', path: '/private/store/paste.md', privateSnapshot: true };
    if (id === 'project' && reference.logicalPath === paths[0]) {
      signal?.addEventListener('abort', () => log.push('abort'));
      await new Promise(resolve => setTimeout(resolve, 800));
    }
    if (options.has('missingPath')) throw Error('Unavailable');
    const path = root + (id === 'attachment' ? '另一个目录/' : '') + reference.logicalPath;
    return options.has('legacyHost') ? { path, kind: 'file' } : { path, kind: 'file', privateSnapshot: false };
  };
  host.resources.readResourceReference = async (_session, reference) => {
    log.push('content');
    return { logicalPath: reference.logicalPath, content: '# Plan', sizeBytes: 6, fileSizeBytes: 6, startLine: 1, endLine: 1 };
  };
  host.readChange = async () => ({ workspaceId: file.workspaceId, path: file.path, before: 'a\n', after: 'b\n' });
  const activities: SessionProjection['activities'] = paths.map((path, i) => ({
    kind: 'tool', activityId: 'activity:' + i, sequence: i + 2, runId, status: 'completed', label: i === 2 ? 'fs.edit' : 'fs.read',
    tool: i === 2 ? { operation: 'fs.edit', resources: [], recordId: 'record:edit', fileChanges: [file] }
      : { operation: 'fs.read', recordId: 'record:' + i, resources: [{ kind: 'workspacePath', label: offline && i === 0 ? root + path : path,
          workspaceId: i === 0 ? 'project' : 'attachment', logicalPath: path }] },
  }));
  return { ...base, revision: 4, activities, run: { runId, profileId: 'profile:preview', status: 'running', workspaceBindings: [] },
    fileChangeRounds: [{ runId, recordIds: ['record:edit'] }],
    timeline: [{ kind: 'toolGroup', timelineId: 'timeline:paths', activityIds: activities.map(a => a.activityId), sequence: 2 }],
  };
}
