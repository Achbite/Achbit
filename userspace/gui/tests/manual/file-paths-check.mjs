import assert from 'node:assert/strict';

export async function checkFilePaths({ cmd, navigate, click, key, evaluate, until, frame, record }) {
  const delay = ms => new Promise(done => setTimeout(done, ms));
  const names = '.local-agent__tool-file-link strong span';
  const hint = '.conversation-file-path-hint:popover-open';
  const tooltip = `document.querySelector('${hint}')`;
  const root = '/Users/demo/Desktop/Project/Achbit/Achbit-dev-main/';
  const hover = async (selector, index = 0) => {
    // Finish scrolling before moving the pointer. A wheel by itself must not open the next row.
    await evaluate(`document.querySelectorAll('${selector}')[${index}].scrollIntoView({block:'nearest'})`);
    await frame();
    const point = await evaluate(`(()=>{const e=document.querySelectorAll('${selector}')[${index}], r=e.getBoundingClientRect();
      const x=r.x+r.width/2, y=r.y+r.height/2;
      if (!e.contains(document.elementFromPoint(x,y))) throw Error('File hover target is obstructed: ${selector} ${index}');
      return {x,y}})()`);
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', ...point });
    await frame();
  };
  const leave = async () => {
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x: 8, y: 8 });
    await until('!' + tooltip);
  };
  const expectHint = async (expected, label) => {
    const path = `(${tooltip}?.querySelector('.change-hint-full-path') ?? ${tooltip})?.textContent`;
    await until(`${path}===${JSON.stringify(expected)}`);
    const value = await evaluate(`(()=>{const tip=${tooltip}, r=tip.getBoundingClientRect();
      return { path:${path}, one:document.querySelectorAll('${hint}').length===1,
        native:!!document.querySelector('.local-agent__tool-file-link[title], .conversation-change-file[title]'),
        described:!!document.querySelector('[aria-describedby="'+tip.id+'"]'),
        fits:r.left>=0 && r.right<=innerWidth && r.top>=0 && r.bottom<=innerHeight && tip.scrollWidth<=tip.clientWidth,
        log:window.fileHintLog };})()`);
    await record(label, value, value.one && !value.native && value.path === expected && value.described && value.fits);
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
    assert.equal(await evaluate(`document.querySelectorAll('.local-agent__tool-file-link[title]').length`), 0);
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
    await until(`${tooltip}?.querySelector('.change-hint-line.is-added code')?.textContent === 'b'`);
    assert.equal(await evaluate(`${tooltip}.querySelector('.change-hint-line.is-removed code').textContent`), 'a');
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
    assert.ok(await evaluate(`(() => {const tip=${tooltip}.getBoundingClientRect();
      const list=document.querySelector('${file}').closest('.conversation-change-list').getBoundingClientRect();
      return tip.height>0 && (tip.bottom<=list.top || tip.top>=list.bottom)})()`), 'path leaves adjacent file rows uncovered');
    await key('Escape'); await until('!' + tooltip);
    assert.ok(await evaluate(`document.querySelector('${file}').closest('button').title === '' && document.querySelector('${file}').getClientRects().length>0`));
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

  await navigate('reader-workbench', { changeOverlay: 'wide', fileHints: '1' });
  await until("document.querySelector('.local-agent__tool-group-summary')");
  await click('.local-agent__tool-group-summary');
  await until(`document.querySelectorAll('${names}').length===3`);
  await hover(names); await until("fileHintLog.includes('project')");
  await key('Escape'); await delay(900);
  assert.deepEqual(await evaluate('fileHintLog'), ['project', 'abort']);
  assert.equal(await evaluate(`!!${tooltip}`), false, 'a cancelled lookup cannot open its tooltip later');
  await key('Tab');
  await evaluate(`document.querySelectorAll('.local-agent__tool-file-link')[2].focus()`);
  await expectHint(root+'src/services/hostTarget.ts', 'keyboard-edit');
  assert.equal(await evaluate(`${tooltip}.querySelector('.change-hint-path').innerText`), root+'src/services/hostTarget.ts');
  assert.equal(await evaluate(`${tooltip}.getAttribute('aria-label')`), root+'src/services/hostTarget.ts');
  await hover(names, 1);
  await expectHint(root+'另一个目录/开发规划方案.md', 'keyboard-to-pointer');
  await leave();

  await checkChangeHints({ cmd, navigate, click, key, evaluate, until, frame, record, hover, leave, delay });
}

async function checkChangeHints({ cmd, navigate, click, key, evaluate, until, frame, record, hover, leave, delay }) {
  const dock = '.conversation-change-dock', trigger = dock+' .conversation-changes-heading';
  const list = dock+' .conversation-change-list', rows = list+' .conversation-change-file';
  const more = list+' .conversation-change-more', hint = '.conversation-change-hint:popover-open';
  const code = hint+' .change-hint-code', body = '.local-agent__body';
  const q = selector => `document.querySelector('${selector}')`;
  const path = `${q(hint)}?.querySelector('.change-hint-path > span')?.textContent`;
  const show = async (index, name) => {
    await hover(rows, index - 1);
    await until(`${path}==='src/${name}'`);
  };
  const wheel = async (selector, deltaY) => {
    const point = await evaluate(`(()=>{const r=${q(selector)}.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
    await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', ...point, deltaX: 0, deltaY });
    await frame();
  };
  const open = async (width, height, options) => {
    await cmd('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
    await navigate('reader-workbench', { changeOverlay: 'wide', hoverChanges: 1, ...options });
    await until(`${q(trigger)} && ${q(body)}.scrollTop > 0`);
    await click(trigger);
  };
  await open(1350, 880, { holdLastChange: 1, language: 'zh-CN' });
  await show(1, 'audit.py');
  await until(`${q(code+' .tok-keyword')}`);
  const long = await evaluate(`({lines:document.querySelectorAll('${code} .is-added').length,
    count:${q(hint+' .conversation-diff-counts')}.textContent, height:${q(hint)}.offsetHeight,
    width:${q(hint)}.offsetWidth, body:${q(body)}.scrollTop, list:${q(list)}.scrollTop})`);
  await record('long-change', long, long.lines===45 && long.count==='+45-0' && long.width===672 && long.height===420);
  for (const end of [false, true]) {
    await evaluate(`${q(code)}.scrollLeft = ${end ? q(code)+'.scrollWidth' : '0'}`);
    await frame();
    const coverage = await evaluate(`(() => {
      const viewport=${q(code)}, left=viewport.getBoundingClientRect().left+viewport.clientLeft;
      const rows=[...viewport.querySelectorAll('.change-hint-line')];
      return { x:viewport.scrollLeft, limit:viewport.scrollWidth-viewport.clientWidth,
        empty:rows.some(row=>!row.querySelector('code').textContent),
        extraInk:!!viewport.querySelector('mark'),
        covered:rows.every(row=>{
          const r=row.getBoundingClientRect(), number=row.querySelector('.change-hint-number').getBoundingClientRect();
          return r.left<=left+.5 && r.right>=left+viewport.clientWidth-.5 && Math.abs(number.left-left)<.5
            && getComputedStyle(row).backgroundColor!=='rgba(0, 0, 0, 0)';
        }) };
    })()`);
    await record('change-coverage-'+(end?'right':'left'),coverage,coverage.covered && coverage.empty
      && !coverage.extraInk && coverage.limit>600 && coverage.x===(end?coverage.limit:0));
  }
  await wheel(code, 200); await until(`${q(code)}?.scrollTop>0`);
  assert.deepEqual(await evaluate(`[${q(body)}.scrollTop,${q(list)}.scrollTop]`), [long.body, long.list]);
  await show(2, 'achbitGui.css');
  await until(q(code+' mark'));
  const small = await evaluate(`({numbers:[...document.querySelectorAll('${code} .change-hint-number')].map(n=>n.textContent),
    gap:${q(code+' .change-hint-gap')}.innerText, count:${q(hint+' .conversation-diff-counts')}.textContent,
    height:${q(hint)}.offsetHeight, fits:${q(code)}.scrollHeight<=${q(code)}.clientHeight,
    old:${q(code+' .is-removed mark')}?.textContent, added:${q(code+' .is-added mark')}?.textContent})`);
  await record('small-change', small, small.numbers.join() === '101,102,103,102,103' && small.gap==='100 行未修改'
    && small.count==='+1-2' && small.height<long.height && small.fits && !!small.old && !!small.added);
  await show(3, 'menu.ts');
  await until(`${q(code+' .change-hint-gap')}?.textContent==='3 行未修改'`);
  await hover(rows, 1); await hover(rows, 0); await hover(code);
  await delay(450);
  assert.equal(await evaluate(path), 'src/menu.ts', 'crossing sibling rows preserves the chosen Diff');
  await show(2, 'achbitGui.css'); await hover(more); await leave();
  await click(more); await until(`document.querySelectorAll('${rows}').length===53`);
  await show(1, 'audit.py'); await wheel(list, 110); await until(`${q(list)}.scrollTop>0`);
  await delay(500);
  assert.equal(await evaluate(`!!${q(hint)}`), false, 'scrolling rows under the pointer must not open another preview');
  assert.equal(await evaluate(`${q(body)}.scrollTop`), long.body);
  for (const [i,name,text] of [[4,'empty.txt','无文本差异'],[5,'image.png','二进制文件'],[6,'missing.rs','missing file receipt']]) {
    await show(i,name);
    await until(`${q(code)}?.innerText.includes('${text}')`);
  }
  await leave(); await key('Tab'); await evaluate(`${q(rows)}.focus()`);
  await until(`${path}==='src/audit.py' && ${q(code+' .is-added')}`);
  await key('PageDown'); await until(`${q(code)}.scrollTop>0`);
  await key('End'); await until(`${path}?.endsWith('last.ts')`);
  const last = await evaluate(path);
  await key('ArrowUp'); await until(`${path}==='src/file-52.ts'`);
  await evaluate('releaseLastChange()'); await delay(450);
  assert.equal(await evaluate(path), 'src/file-52.ts');
  assert.ok(await evaluate(`${q(code)}.innerText.includes('after file-52.ts')`));
  await key('Home'); await key('ArrowDown'); await until(`${path}==='src/achbitGui.css'`);
  assert.equal(await evaluate(`${q(body)}.scrollTop`), long.body, 'moving within the pill leaves the transcript in place');
  assert.equal(await evaluate(`document.activeElement.getAttribute('aria-description')`), 'src/achbitGui.css');
  await key('Escape'); await until(`!${q(hint)} && !${q(list)}.hidden`);
  await key('Escape'); await until(`${q(list)}.hidden && document.activeElement===${q(trigger)}`);
  await click(trigger); await click(more); await show(29, 'file-29.ts');
  await hover(rows, 52); await until(`${path}===${JSON.stringify(last)} && ${q(code)}?.innerText.includes('last.ts')`);
  await click(rows+'[aria-description="'+last+'"]');
  await until(`${q('.reader-tab--active')}?.textContent.includes('last.ts') && ${q('.reader-pane:not([hidden]) .cm-insertedLine')}?.textContent.includes('after nested/')`);
  const opened = await evaluate(`${q('.reader-pane:not([hidden]) .cm-insertedLine')}.textContent`);
  await record('last-change', {last,opened}, opened === 'after '+last.slice(4) && !await evaluate(`!!${q(hint)}`));

  await open(390, 500, { language: 'en-US' });
  await evaluate(`document.documentElement.dataset.theme='dark'`);
  await click(more); await show(1,'audit.py'); await until(q(code+' .tok-keyword'));
  const short = await evaluate(`(()=>{const t=${q(hint)}.getBoundingClientRect(),l=${q(list)}.getBoundingClientRect();
    const hit=el=>{const r=el.getBoundingClientRect();return el.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};
    return {top:t.top,bottom:t.bottom,width:t.width,list:l.top,chip:hit(${q(trigger)}),input:hit(${q('.local-agent__composer > textarea')}),rows:hit(${q(rows)})}})()`);
  await record('short-change', short, short.top>=0 && short.width<=390 && short.bottom<=short.list+0.5
    && short.bottom-short.top>=68 && short.chip && short.input && short.rows);

  await cmd('Emulation.setDeviceMetricsOverride', {width:1350,height:840,deviceScaleFactor:1,mobile:false});
  await navigate('reader-workbench',{changeOverlay:'wide',hoverChanges:1,settledChanges:1,language:'en-US'});
  const round = '.conversation-changes--round .conversation-change-file';
  await until(q(round)); await hover(round,1);
  await until(`${q(code+' .change-hint-gap')}?.textContent==='100 unmodified lines'`);
  const title = await evaluate(path);
  await record('round-change', {title}, title==='userspace/gui/src/achbit-gui/achbitGui.css'
    && await evaluate(`document.querySelectorAll('${hint}').length===1 && !document.querySelector('${round}[title]')`));

  // Unlike the pill, a finished round scrolls the transcript itself. A queued
  // follow frame must not take a keyboard-focused file back out of view.
  await leave();
  const expand = '.conversation-changes--round .conversation-change-more';
  await key('Tab');
  await evaluate(`${q(expand)}.focus({preventScroll:true})`);
  await key('Enter');
  await until(`document.querySelectorAll('${round}').length===53 && ${q(body)}.hasAttribute('data-following-tail')`);
  await frame();
  await key('Tab','Tab',8);
  const position = () => evaluate(`(() => {
    const b=${q(body)}, rows=[...document.querySelectorAll('${round}')], target=document.activeElement;
    const r=target.getBoundingClientRect(), box=b.getBoundingClientRect();
    return {index:rows.indexOf(target), following:b.hasAttribute('data-following-tail'),
      visible:r.top>=box.top-.5 && r.bottom<=Math.min(box.bottom,${q('.local-agent__composer')}.getBoundingClientRect().top)+.5};
  })()`);
  await until(`document.activeElement===document.querySelectorAll('${round}')[52] && ${path}?.endsWith('last.ts')`);
  assert.deepEqual(await position(),{index:52,following:true,visible:true});
  await key('Home'); await until(`${path}?.endsWith('audit.py')`);
  const first=await position();
  await cmd('Emulation.setDeviceMetricsOverride',{width:1320,height:815,deviceScaleFactor:1,mobile:false});
  await frame(); await frame();
  const resized=await position();
  await key('End'); await until(`${path}?.endsWith('last.ts')`);
  const lastRow=await position();
  await record('round-keyboard-position',{first,resized,lastRow},[first,resized].every(s=>s.index===0 && !s.following && s.visible)
    && lastRow.index===52 && lastRow.following && lastRow.visible);
}
