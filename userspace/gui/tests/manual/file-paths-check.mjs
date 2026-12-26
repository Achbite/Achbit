import assert from 'node:assert/strict';

export async function checkFilePaths({ cmd, navigate, click, key, evaluate, until, frame, record }) {
  const delay = ms => new Promise(done => setTimeout(done, ms));
  const names = '.local-agent__tool-file-link strong span';
  const hint = '.conversation-file-path-hint:popover-open';
  const tooltip = `document.querySelector('${hint}')`;
  const root = '/Users/demo/Desktop/Project/Achbit/Achbit-dev-main/';
  const hover = async (selector, index = 0) => {
    const point = await evaluate(`(()=>{const e=document.querySelectorAll('${selector}')[${index}];
      e.scrollIntoView({block:'nearest'});const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', ...point });
    await frame();
  };
  const leave = async () => {
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 8, y: 8 });
    await until('!' + tooltip);
  };
  const expectHint = async (expected, label) => {
    await until(`${tooltip}?.textContent===${JSON.stringify(expected)}`);
    const value = await evaluate(`(()=>{const tip=${tooltip}, r=tip.getBoundingClientRect();
      return { path:tip.textContent, one:document.querySelectorAll('${hint}').length===1,
        described:!!document.querySelector('[aria-describedby="'+tip.id+'"]'),
        fits:r.left>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight && tip.scrollWidth<=tip.clientWidth,
        log:window.fileHintLog };})()`);
    await record(label, value, value.one && value.described && value.fits);
  };
  for (const [width, language, theme] of [[1280,'zh-CN','light'],[390,'en-US','dark']]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width, height: 820, deviceScaleFactor: 1, mobile: false });
    await navigate('reader-workbench', { changeOverlay: 'wide', fileHints: '1', language });
    await until("document.querySelector('.local-agent__tool-group-summary')");
    await evaluate(`document.documentElement.dataset.theme='${theme}'`);
    await click('.local-agent__tool-group-summary');
    await until(`document.querySelectorAll('${names}').length===3`);
    assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll('${names}'), e=>e.innerText)`),
      ['开发规划方案.md', '开发规划方案.md', 'hostTarget.ts']);
    await hover(names); await leave(); await delay(300);
    assert.deepEqual(await evaluate('window.fileHintLog'), [], 'no eager or passing read');
    await hover(names); await until("window.fileHintLog.includes('project')");
    await hover(names, 1);
    await until("window.fileHintLog.includes('abort')");
    await delay(850);
    await expectHint(root+'另一个目录/开发规划方案.md', 'attachment-'+width);
    assert.deepEqual(await evaluate('window.fileHintLog'), ['project', 'abort', 'attachment']);
    await key('Escape'); await until('!' + tooltip); await leave();
    await hover(names, 2); await expectHint(root+'src/services/hostTarget.ts', 'edit-'+width);
    await leave();
    await key('Tab');
    await evaluate(`document.querySelector('.local-agent__tool-file-link').focus()`);
    await expectHint(root+'技术方案/开发规划方案.md', 'focus-'+width);
    await key('Escape'); await until('!' + tooltip);
    assert.equal(await evaluate("document.activeElement.matches('.local-agent__tool-file-link')"), true);
    assert.equal(await evaluate("window.fileHintLog.includes('content')"), false);
    await click('.local-agent__tool-file-heading button[aria-expanded]');
    const preview = '.conversation-changes--inline .conversation-change-file > span';
    await until(`document.querySelector('${preview}') && window.fileHintLog.includes('content')`);
    await hover(preview); await expectHint(root+'技术方案/开发规划方案.md', 'inline-'+width);
    await leave();
    await click('.conversation-change-dock .conversation-changes-heading');
    const file = '.conversation-change-dock .conversation-change-file > span';
    await until(`document.querySelector('${file}')`);
    await hover(file); await expectHint(root+'src/services/hostTarget.ts', 'compact-'+width);
    await leave();
  }
  await navigate('reader-workbench', { changeOverlay: 'wide', fileHints: '1', recordedPath: '1' });
  await until("document.querySelector('.local-agent__tool-group-summary')");
  await click('.local-agent__tool-group-summary');
  await hover(names); await expectHint(root+'技术方案/开发规划方案.md', 'absolute-recorded-path');
  assert.deepEqual(await evaluate('window.fileHintLog'), [], 'absolute receipt needs no host lookup');
  await hover(names, 1); await expectHint('开发规划方案.md', 'branch-snapshot');
  assert.deepEqual(await evaluate('window.fileHintLog'), ['attachment']);
  await leave();
  await navigate('reader-workbench', { changeOverlay: 'wide', fileHints: '1', legacyHost: '1' });
  await until("document.querySelector('.local-agent__tool-group-summary')");
  await click('.local-agent__tool-group-summary');
  await hover(names, 1); await expectHint('开发规划方案.md', 'unmarked-snapshot');
  await hover(names, 2); await expectHint('src/services/hostTarget.ts', 'unmarked-project');
  assert.deepEqual(await evaluate('window.fileHintLog'), ['attachment', 'project']);
  await leave();
  await navigate('reader-workbench', { changeOverlay: 'wide', fileHints: '1', missingPath: '1' });
  await until("document.querySelector('.local-agent__tool-group-summary')");
  await click('.local-agent__tool-group-summary'); await hover(names, 2);
  await expectHint('src/services/hostTarget.ts', 'unavailable-recorded-path');
}
