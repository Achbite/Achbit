import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('expanded Mac shell details explain only a recorded tag-lock report in both languages', async t => {
  const [{ ToolActivityGroup }, { ConversationVirtualRow }] = await loadGuiModules(t, [
    '/src/components/local-agent/ToolActivityDetails.tsx', '/src/components/local-agent/ConversationVirtualRow.tsx',
  ]);
  const layout = { state: new Map([['tool-group:expanded', true], ['tool:tag:expanded', true]]) };
  const ref = 'refs/tags/sample';
  const stderr = `fatal: update_ref failed for ref '${ref}': cannot lock ref '${ref}': Unable to create '/repo/.git/${ref}.lock': Operation not permitted`;
  const render = (language, reasonCode) => {
    const shell = { command: `git update-ref ${ref} ${'f'.repeat(40)}`, executionScope: 'workspace', cwd: '.', terminal: false,
      sandbox: { v: 1, selectedBackend: 'sandbox-exec', actualBackend: 'sandbox-exec', phase: 'run', operation: 'wait',
        commandStarted: 'unknown', networkGranted: false, processReaped: true, reasonCode },
      result: { stdout: '', stderr, exitCode: 128, durationMs: 7, timedOut: false, truncated: false,
        environment: { shell: '/bin/bash', writeScope: 'authorizedResources' } } };
    const activity = { activityId: 'tag', kind: 'tool', status: 'failed', label: 'bash',
      tool: { operation: 'bash', resources: [], error: { code: 'bash_exit_nonzero', message: 'original exit 128' }, shell } };
    return renderToStaticMarkup(createElement(ConversationVirtualRow, {
      rowKey: 'tag', eager: true, virtualizer: { layout: () => layout },
      children: () => createElement(ToolActivityGroup, { activities: [activity], language, onExpand() {}, onOpenWorkspaceResource() {} }),
    }));
  };
  for (const [language, explanation, nextStep, exit] of [
    ['en-US', /Git reported .+lock file\. The error does not identify the cause/, /macOS workspace shell has no tag-write grant.+manually.+if policy allows.+Host/, /Exit 128/],
    ['zh-CN', /Git 报告创建该标签的锁文件.+不能确定原因/, /macOS 工作区 Shell 不提供标签写入授权.+手动.+在策略允许时另行申请宿主执行权限/, /退出码 128/],
  ]) {
    const current = render(language, 'macos_git_tag_lock_reported');
    assert.match(current, explanation);
    assert.match(current, nextStep);
    const historical = render(language, 'bash_exit_nonzero');
    assert.doesNotMatch(historical, explanation, 'do not reinterpret identical historical stderr');
    assert.doesNotMatch(historical, nextStep);
    for (const html of [current, historical]) {
      assert.match(html, /bash_exit_nonzero/);
      assert.match(html, exit);
      assert.match(html, /<pre>fatal: update_ref failed.+sample\.lock.+Operation not permitted<\/pre>/);
    }
  }
});
