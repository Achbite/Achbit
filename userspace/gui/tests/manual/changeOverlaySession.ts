import type { SessionProjection } from '@achbit/protocol';
import type { ConversationHost } from '../../src/components/local-agent/ConversationHost';

/** The screenshot's 3+50 case, fed through the normal workbench, change statistics and Reader. */
export function changeOverlaySession(base: SessionProjection, host: ConversationHost): SessionProjection {
  const runId = 'run:overlay', recordId = 'record:overlay-files';
  const params = new URLSearchParams(location.search);
  const mixed = params.has('mixedChanges');
  const settled = params.has('settledChanges');
  const preview = params.has('hoverChanges');
  const names = preview ? ['audit.py', 'achbitGui.css', 'menu.ts', 'empty.txt', 'image.png', 'missing.rs',
    ...Array.from({ length: 46 }, (_, i) => `file-${i + 7}.ts`), 'nested/'.repeat(28) + 'last.ts'] : mixed
    ? ['01-poster.png', 'index.html', '02-void-5s.png', '01-poster.png', '02-void-5s.png', 'long-filename-'.repeat(12) + '.ts']
    : settled ? ['layout/AchbitTaskPanel.tsx', 'layout/AchbitWorkbenchLayout.tsx', 'styles/achbitShell.css', 'util.ts', 'i18n.ts', 'component.tsx', '目录/'.repeat(40) + 'same.ts']
    : ['dto.rs', 'lifecycle.rs', 'local_agent_store.rs', ...Array.from({ length: 50 }, (_, i) => `file-${i + 4}.ts`)];
  const fileChanges = names.map(name => ({ workspaceId: 'fixture', path: settled ? `userspace/gui/src/achbit-gui/${name}` : `src/${name}`, kind: 'modify' as const, before: { exists: true }, after: { exists: true } }));
  const originalRead = host.readChange;
  const lastRead = params.has('holdLastChange')
    ? new Promise<void>(resolve => { Object.assign(window, { releaseLastChange: resolve }); })
    : undefined;
  host.readChange = async (session, record, i, signal) => {
    if (record !== recordId || session !== base.sessionId || !fileChanges[i]) return originalRead(session, record, i, signal);
    if (names[i].endsWith('.png')) throw { code: 'file_change_binary_content' };
    if (lastRead && i === names.length - 1) await lastRead;
    if (preview) {
      const info = { workspaceId: 'fixture', path: fileChanges[i].path };
      if (i === 0) return { ...info, before: null, after: [
        'from pathlib import Path', 'import json', 'root = Path(__file__).resolve().parent', '',
        'def read_entry(name):', '    return json.loads((root / name).read_text())', '',
        ...Array.from({ length: 38 }, (_, n) => `item_${n} = read_entry("${n === 1 ? 'nested/'.repeat(30) : ''}entry-${n}.json")`),
      ].join('\n') + '\n' };
      if (i === 1) {
        const start = '.shared {}\n'.repeat(100) + '   .suggestions, .permissions,\n';
        const end = '   transform-origin: center bottom;\n}\n';
        return { ...info, before: start + '   .path, .model-menu,\n   .context-popover {\n' + end,
          after: start + '   .path, .model-context-popover {\n' + end };
      }
      if (i === 2) {
        const content = (n: number) => `const count = ${n};\n` + 'same();\n'.repeat(5) + `const total = count * ${n};\n`;
        return { ...info, before: content(1), after: content(2) };
      }
      if (i === 3) return { ...info, before: 'unchanged', after: 'unchanged' };
      if (i === 5) throw Error('missing file receipt');
    }
    return { workspaceId: 'fixture', path: fileChanges[i].path, before: `before ${names[i]}\n`, after: `after ${names[i]}\n` };
  };
  const common = { createdAt: '2026-11-26T02:57:00Z', filesystemReferences: [], pluginSelections: [], feedback: null };
  const messages: SessionProjection['messages'] = [
    { ...common, sequence: 1, messageId: 'overlay:question', role: 'user', content: '请检查本轮文件修改。' },
    { ...common, sequence: 3, messageId: 'overlay:answer', role: 'assistant', runId, providerRequestId: 'provider:overlay',
      content: Array.from({ length: 32 }, (_, i) => i === 20 && params.has('readerLink')
        ? '[查看本轮文件变更的完整记录，了解每个文件的修改内容、关联说明、复核结果以及后续需要检查的项目。](https://example.org/reader)'
        : `检查记录 ${i + 1}：保留当前阅读位置，文件变更明细可以单独查看。`).join('\n\n') },
  ];
  const activities: SessionProjection['activities'] = [{ kind: 'tool', activityId: 'activity:overlay', sequence: 2,
    runId, status: 'completed', label: 'fs.edit', tool: { operation: 'fs.edit', resources: [], recordId, fileChanges } }];
  if (params.has('shellWait')) activities.push({ kind: 'tool', activityId: 'activity:waiting', sequence: 4,
    runId, callId: 'call:waiting', status: 'active', label: 'bash', tool: { operation: 'bash', resources: [],
      process: { jobId: 'job:waiting', blocking: true, command: 'make check',
        output: { stdout: '', stderr: '', stdoutBytes: 0, stderrBytes: 0, truncated: false } } } });
  return { ...base, revision: 3, run: { runId, profileId: 'profile:preview', status: settled ? 'completed' : 'running', workspaceBindings: [] },
    messages, activities,
    fileChangeRounds: [{ runId, recordIds: [recordId] }],
    timeline: [{ kind: 'message', timelineId: 'timeline:1', messageId: 'overlay:question', sequence: 1 },
      { kind: 'toolGroup', timelineId: 'timeline:2', activityIds: ['activity:overlay'], sequence: 2 },
      { kind: 'message', timelineId: 'timeline:3', messageId: 'overlay:answer', streamId: 'stream:overlay', sequence: 3 }],
    contextUsage: { runId, providerRequestId: 'provider:overlay', providerRuntimeRef: 'fixture', sequence: 3, updatedAt: common.createdAt, inputTokens: 3500, outputTokens: 100, contextWindowTokens: 10000 },
  };
}
