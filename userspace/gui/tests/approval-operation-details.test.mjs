import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule } from './gui-projection-contract.mjs';

const source = '/src/components/local-agent/ApprovalOperationDetails.tsx';
const render = (component, preview, language, options = { inline: true }) =>
  renderToStaticMarkup(createElement(component, { preview, language, ...options }));

test('manual, automated and expired container approvals expose the command and risk without engine records', async t => {
  const { ApprovalOperationDetails, approvalSummary } = await loadGuiModule(t, source);
  const request = { action: 'exec', container: 'atlas', image: null, network: null, command: 'pnpm test 中文', cwd: '/app', timeout: 90, reason: 'Verify {0}' };
  const target = { engine: { endpoint: 'unix:///var/run/docker.sock' }, id: 'internal-id', image: 'sha256:internal',
    name: '/atlas', user: 'node', networkMode: 'bridge', privileged: true, capAdd: ['SYS_ADMIN'],
    mounts: [{ Source: '/shared', Destination: '/app', RW: true }] };
  // The kernel formats Input in struct order and projects its arguments through a JSON map.
  const summary = [request, target].map(value => JSON.stringify(value, null, 2)).join('\n');
  const preview = { summary, operation: { toolName: 'container', arguments: { request: { reason: request.reason, ...request }, target } },
    effects: ['process', 'workspaceMutation'], logicalTargets: ['.'] };
  const before = structuredClone(preview);
  for (const language of ['en-US', 'zh-CN']) {
    const text = approvalSummary(preview, language);
    for (const fact of ['atlas', request.command, request.reason]) assert.ok(text.includes(fact), text);
    assert.doesNotMatch(text, /\{\s*"|sha256:|docker\.sock|internal-id/);
    for (const options of [{ inline: true }, { inline: true, readOnly: true }, { inline: false }]) {
      const html = render(ApprovalOperationDetails, preview, language, options);
      for (const fact of ['node', 'bridge', '/shared → /app', 'SYS_ADMIN', language === 'zh-CN' ? '特权模式' : 'Privileged'])
        assert.ok(html.includes(fact), html);
      if (options.inline) assert.ok(html.includes(request.command));
      assert.doesNotMatch(html, /sha256:|docker\.sock|internal-id|workspaceMutation|Raw arguments|原始参数|&quot;command&quot;/);
    }
  }
  assert.deepEqual(preview, before);
  const custom = 'Warning: verify the remote engine first';
  assert.equal(approvalSummary({ ...preview, summary: custom }, 'zh-CN'), custom);
  const warning = render(ApprovalOperationDetails, { ...preview, summary: custom }, 'zh-CN');
  for (const fact of [custom, request.command, request.reason]) assert.ok(warning.includes(fact), warning);
  const extra = approvalSummary({ ...preview, summary: summary + '\n' + custom }, 'en-US');
  assert.ok(extra.includes(custom) && extra.includes(request.command) && !extra.includes('docker.sock'));
});

test('temporary and inspected containers show the image, network and mounted access, without storage identifiers', async t => {
  const { ApprovalOperationDetails } = await loadGuiModule(t, source);
  function card(request, target) {
    const summary = [request, target].map(value => JSON.stringify(value, null, 2)).join('\n');
    return render(ApprovalOperationDetails, { summary, logicalTargets: ['.'], effects: ['process'],
      operation: { toolName: 'container', arguments: { request, target } } }, 'en-US');
  }
  const temporary = card({ action: 'create', image: 'node:22', network: 'none' },
    { create: { project: '/atlas', network: 'none', workRoot: '/sessions/private/work' } });
  for (const fact of ['node:22', 'Network disabled', '/atlas → /project · Read only', '/work · Read/write'])
    assert.ok(temporary.includes(fact), temporary);
  const existing = card({ action: 'inspect', container: 'private-id' }, { id: 'private-id', name: '/atlas', networkMode: 'host' });
  assert.match(existing, /Inspect container atlas/);
  assert.match(existing, /host/);
  assert.doesNotMatch(temporary + existing, /private|workRoot|networkMode/);
});

test('approval facts keep outbound content and custom warnings but omit file content and internal metadata', async t => {
  const { ApprovalOperationDetails } = await loadGuiModule(t, source);
  const preview = { summary: 'Check this before sending', logicalTargets: ['https://api.github.com'], effects: ['external'],
    operation: { toolName: 'github.pr.create', arguments: { account: 'atlas', repository: 'demo/web', head: 'new-branch',
      base: 'main', title: '标题 {1}', body: 'Line one\nLine two', draft: false, internal: 'not-user-facing' } } };
  const html = render(ApprovalOperationDetails, preview, 'zh-CN');
  for (const fact of [preview.summary, 'https://api.github.com', '@atlas', 'demo/web', 'new-branch', 'main', '标题 {1}', 'Line one\nLine two'])
    assert.ok(html.includes(fact), html);
  assert.doesNotMatch(html, /not-user-facing/);
  const file = { summary: 'Save the draft', logicalTargets: ['/shared/report.md'], effects: ['workspaceMutation'],
    operation: { toolName: 'fs.write', arguments: { path: '/shared/report.md', content: 'private text' } },
    fileAccess: { read: [], write: ['/shared/report.md'] } };
  const details = render(ApprovalOperationDetails, file, 'en-US', { inline: false });
  assert.ok(details.includes('/shared/report.md'));
  assert.doesNotMatch(details, /private text|workspaceMutation/);
});

test('GUI labels reconstruct only recognized service, desktop and dispatch summaries', async t => {
  const { ApprovalOperationDetails, approvalSummary } = await loadGuiModule(t, source);
  const service = { summary: 'With host user permissions: Start service: "pnpm" ["dev","--name","two words"] in "/project"',
    logicalTargets: ['browser:service:start'], effects: ['process', 'external'], operation: { toolName: 'browser.service',
      arguments: { action: 'start', command: 'pnpm', args: ['dev', '--name', 'two words'], directory: '/project', url: 'http://localhost:5173' } } };
  const html = render(ApprovalOperationDetails, service, 'zh-CN');
  for (const fact of ['pnpm dev --name', 'two words', 'http://localhost:5173', '/project', '宿主机']) assert.ok(html.includes(fact), html);
  assert.doesNotMatch(html, /browser:service|\[&quot;/);
  const desktop = { summary: 'Run computer.control: computer:desktop', logicalTargets: ['computer:desktop'], effects: ['external'],
    operation: { toolName: 'computer.control', arguments: { action: 'listApps' } } };
  assert.doesNotMatch(render(ApprovalOperationDetails, desktop, 'zh-CN'), /computer:desktop/);
  const agent = { summary: 'Subagent capacity · concurrentTasks: 3/3 → 4\nTesting', logicalTargets: ['Keyboard'], effects: [],
    operation: { toolName: 'agent', arguments: { task: 'Check tabs', requestCapacity: 'Testing' } },
    reviewPolicy: { subject: 'subagentCapacity', capacity: { ownerRunId: 'run:private', needs: [{ resource: 'concurrentTasks', used: 3, limit: 3, requested: 4 }] } } };
  const capacity = render(ApprovalOperationDetails, agent, 'zh-CN');
  for (const fact of ['3', '4', 'Testing', 'Check tabs']) assert.ok(capacity.includes(fact));
  assert.doesNotMatch(capacity, /run:private|concurrentTasks/);
  for (const preview of [service, desktop, agent]) {
    const summary = 'Additional warning · ' + preview.summary;
    assert.equal(approvalSummary({ ...preview, summary }, 'zh-CN'), summary);
  }
});

test('desktop approvals distinguish capture scopes and screenshot observations in the summary and history', async t => {
  const { ApprovalOperationDetails, approvalSummary } = await loadGuiModule(t, source);
  const desktop = args => {
    const input = args.action === 'capture' ? args : { app: 'Notes', ...args };
    const target = 'computer:' + (input.app ?? 'desktop');
    return { summary: 'Run computer.control: ' + target, logicalTargets: [target], effects: ['external'],
      operation: { toolName: 'computer.control', arguments: input } };
  };
  for (const [args, zh, en] of [
    [{ action: 'capture', display: 'primary' }, '主屏幕', 'Primary display'],
    [{ action: 'capture', windowId: 7 }, '窗口 7', 'Window 7'],
    [{ action: 'observe', windowId: 8, observationType: 'pixels' }, '包含截图', 'Includes screenshot'],
    [{ action: 'observe', includeScreenshot: true }, '包含截图', 'Includes screenshot'],
    [{ action: 'observe', windowId: 8 }, 'Windows 会附带窗口截图', 'Windows includes a window screenshot'],
    [{ action: 'click', observationId: 'sample', x: 9, y: 3, coordinateSpace: 'imagePixels' }, '图像像素', 'Image pixels'],
  ]) {
    const preview = desktop(args);
    for (const [language, expected] of [['zh-CN', zh], ['en-US', en]]) {
      assert.ok(approvalSummary(preview, language).includes(expected), expected);
      for (const options of [{inline:true}, {readOnly:true}]) {
        const card = render(ApprovalOperationDetails, preview, language, options);
        assert.ok(card.includes(expected), card);
        assert.doesNotMatch(card, /computer:desktop|&quot;action&quot;/);
      }
    }
  }
  const plain = desktop({ action: 'observe', windowId: 8, mode: 'foreground', includeScreenshot: false });
  assert.doesNotMatch(approvalSummary(plain, 'en-US'), /Includes screenshot/);
});

test('external actions with an empty or service-level target show decision facts in the prompt, automatic details and restart history', async t => {
  const { ApprovalOperationDetails, approvalSummary } = await loadGuiModule(t, source);
  for (const [toolName, logicalTargets] of [
    ['mcp.fixture.dispatch', []], ['mailer.deliver', []],
    ['mcp.qa-first.dispatch', ['QA first: dispatch']], ['mailer.deliver', ['Mail: deliver']],
  ]) {
    for (const language of ['en-US', 'zh-CN']) {
      for (const [recipient, mode] of [['QA-A', 'preview'], ['QA-B', 'submit']]) {
        const preview = { summary: 'Run ' + toolName + (logicalTargets.length ? ': ' + logicalTargets[0] : ''), logicalTargets, effects: ['external'],
          operation: { toolName, arguments: { recipient, mode, dryRun: false, token: 'secret-token', internal: 'internal-id',
            credentials: { recipient: 'private-user' }, content: 'unrelated-file', apiKey: 'private-key' } } };
        const original = structuredClone(preview);
        for (const output of [approvalSummary(preview, language), ...[{ inline: true }, { inline: true, readOnly: true },
          { inline: false }].map(options => render(ApprovalOperationDetails, preview, language, options))]) {
          assert.ok(output.includes(recipient) && output.includes(mode), output);
          assert.doesNotMatch(output, /secret-token|private-key|unrelated-file|private-user|internal-id|apiKey|credentials/);
        }
        assert.deepEqual(preview, original);
      }
    }
  }
  const custom = { summary: 'Review before sending', effects: ['external'], logicalTargets: [],
    operation: { toolName: 'mailer.send', arguments: { action: 'publish', to: ['Ada', 'Lin'], body: 'Visible message',
      target: 'https://name:password@example.invalid/?token=private', mode: 'Bearer private', destination: { name: 'private' } } } };
  const summary = approvalSummary(custom, 'en-US');
  for (const value of [custom.summary, 'publish', 'Ada', 'Lin']) assert.ok(summary.includes(value), summary);
  assert.match(summary, /hidden/i);
  const html = render(ApprovalOperationDetails, custom, 'en-US');
  assert.match(html, /Visible message/);
  assert.doesNotMatch(html + summary, /password|private|\[object Object\]/);
});
