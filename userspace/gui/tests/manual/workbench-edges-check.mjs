import assert from 'node:assert/strict';

// Use screenshots of the actual rendered components, not CSS names, to check edges at the window and between panes.
export async function checkWorkbenchEdges({ navigate, evaluate, until, frame, cmd, click, key, type, record }) {
  const q=s=>`document.querySelector(${JSON.stringify(s)})`;
  const box=s=>evaluate(`${q(s)}.getBoundingClientRect().toJSON()`);
  const at=async(x,y)=>{for(const [type,extras] of [['mouseMoved',{}],['mousePressed',{button:'left',buttons:1,clickCount:1}],['mouseReleased',{button:'left',clickCount:1}]]) await cmd('Input.dispatchMouseEvent',{type,x,y,...extras}); await frame();};
  const metrics=async(width,height)=>{await cmd('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});await frame();};
  const colors=async(points)=>{const {data}=await cmd('Page.captureScreenshot',{format:'png'});return evaluate(`(async()=>{const i=new Image();i.src='data:image/png;base64,${data}';await i.decode();const c=document.createElement('canvas');c.width=i.width;c.height=i.height;const ctx=c.getContext('2d');ctx.drawImage(i,0,0);return ${JSON.stringify(points)}.map(([x,y])=>Array.from(ctx.getImageData(Math.floor(x),Math.floor(y),1,1).data).slice(0,3).join(','))})()`);};
  const hit=s=>evaluate(`(()=>{const e=${q(s)},r=e.getBoundingClientRect();return !!r.width&&e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2));})()`);
  const pane='.local-agent__reader', view='.local-agent__viewport', shell='.achbit-gui-shell', body='.local-agent__body', edit='.local-agent__composer';
  const chip='.conversation-change-dock .conversation-changes-heading', list='.conversation-change-dock .conversation-change-list', actor='.composer-pet__actor', input=edit+' > textarea';
  const gear='.achbit-gui-sidebar-settings', close='.achbit-local-agent-settings__close', read='[data-ui-action="reader.controls.toggle"]';
  await metrics(1440,850); await navigate('reader-workbench',{changeOverlay:'split',surfaceReview:'1'});
  await until(`${q(chip)}?.textContent.includes('53') && ${q('.reader-tab--active')} && ${q(body)}.scrollHeight > ${q(body)}.clientHeight`);
  await evaluate('document.fonts.ready.then(()=>true)'); await frame();
  for(const theme of ['light','dark']) {
    await evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)}`); await frame();
    const r=await box(pane),v=await box(view),s=await box(shell); const x=(v.right+r.left)/2;
    const divider = await box('.reader-resize');
    const hitWidth = await evaluate(`parseFloat(getComputedStyle(${q(pane)}).getPropertyValue('--ac-resize-hit-width'))`);
    assert.ok(hitWidth > 0);
    assert.deepEqual([v.right, divider.width, divider.right], [divider.left, hitWidth, r.left]);
    assert.deepEqual([s.right,s.bottom,r.right,r.bottom],[1440,850,1440,850]);
    const seam=await colors([[x,r.y-3],[x,r.y],[x,r.y+1],[x,400],[x,r.bottom-2],[x,r.bottom-1]]);
    const edge=await colors([[s.right-5,390],[s.right-1,390],[s.right-30,s.bottom-5],[s.right-30,s.bottom-1]]);
    await record('workbench-flush-split-'+theme,{gap:r.left-v.right,seam,edge},new Set(seam).size===1&&edge[0]===edge[1]&&edge[2]===edge[3]);
  }
  await evaluate(`document.documentElement.dataset.theme='light'`); await frame();
  await click('[data-ui-action="reader.controls.toggle-tree"]'); await until(`${q('.reader-tree-panel:not([hidden])')} && ${q(pane)}.contains(${q('.reader-tree-panel')})`);
  for (const theme of ['light','dark']) {
    await evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)}`); await frame();
    const r=await box(pane),tab=await box('.reader-tab--active [role=tab]'),tree=await box('.reader-tree-panel'),doc=await box('.reader-panes');
    const docX=Math.max(r.left+24,Math.min(doc.right-24,tab.x+tab.width/2)),treeX=tree.x+tree.width/2;
    const chat=await box(view);
    const topRow=await colors([chat.left+16,docX,treeX].flatMap(x=>[0,1,3,5].map(d=>[x,r.y+d])));
    const conversationTop=topRow.slice(0,4),documentTop=topRow.slice(4,8),treeTop=topRow.slice(8);
    await record('reader-no-header-strokes-'+theme,{conversationTop,documentTop,treeTop},new Set(topRow).size===1);
  }
  await evaluate(`document.documentElement.dataset.theme='light'`); await frame();
  const before=await box(pane); await click(gear); await until(q('.settings-search input'));
  await type('.settings-search input','插件'); await until(q('.settings-search-result')); await key('Escape'); await until('!'+q('.settings-search-results'));
  await key('Escape'); await until('!'+q(close)); assert.deepEqual(await box(pane),before); assert.ok(await hit(gear));
  // A split Reader intentionally starts with its compact input. Open the real editor to expose its pet.
  const disclosure='[data-ui-action="composer.controls.toggle-expanded"]';
  const expandInput=async()=>{if(await evaluate(q(disclosure)+`?.getAttribute('aria-expanded')==='false'`)) await click(disclosure); await until(q('.composer-pet[data-positioned]'));};
  await expandInput();
  const editorBoxes=[];
  for(const n of [0,1,22]) {
    await evaluate(`window.setSurfaceFileCount(${n})`); await until(n? `${q(chip)}?.textContent.includes('${n}')` : '!'+q(chip)); await frame();
    const e=await box(edit),b=await box(body); editorBoxes.push([e.y,e.bottom,b.bottom]);
    assert.ok(Math.abs(e.bottom-b.bottom-10)<1,'the fade stops near the bottom of the editor');
  }
  assert.deepEqual(editorBoxes[0],editorBoxes[1]); assert.deepEqual(editorBoxes[1],editorBoxes[2]);
  const c=await box(chip), e=await box(edit); const x=c.x+c.width/2;
  await at(x,e.top-9); await until(`Math.abs(${q(actor)}.getBoundingClientRect().left+${q(actor)}.offsetWidth/2-${x})<3`);
  const clearance=(await box('.composer-pet__view')).top-(await box(chip)).bottom;
  await record('workbench-capsule-pet',{editorBoxes,clearance},clearance>0&&await hit(actor)&&await hit(chip));
  await type(input,'保存草稿选区'); await evaluate(`window.savedEditor=${q(input)};window.savedEditor.setSelectionRange(1,4,'backward')`);
  await click(chip); await until(`${q(list)}?.getClientRects().length`); await click(list+' .conversation-change-more'); await until(`document.querySelectorAll('${list} .conversation-change-file').length===22`);
  await key('Escape'); await until(`!${q(list)}?.getClientRects().length`);
  assert.ok(await evaluate(`window.savedEditor===${q(input)} && savedEditor.value==='保存草稿选区' && savedEditor.selectionStart===1 && savedEditor.selectionEnd===4`));
  await evaluate(q(chip)+'.focus()'); await key('Enter'); await until(`${q(list)}.contains(document.activeElement)`); await key('Escape'); await until(`document.activeElement===${q(chip)}`);
  await click(chip); await click(list+' .conversation-change-file'); await until(`${q('.reader-tab--active')}?.innerText.includes('dto.rs') && ${q('.reader-pane:not([hidden]) .cm-insertedLine')}`);
  await click(read); await until('!'+q('.local-agent--reading')); const rect=await box(shell); assert.deepEqual([rect.right,rect.bottom],[1440,850]);
  await evaluate(`${q(body)}.scrollTop=${q(body)}.scrollHeight`); await frame();
  const last=await evaluate(`Array.from(${q(body)}.querySelectorAll('[data-message-id="overlay:answer"] p')).at(-1).getBoundingClientRect().bottom`);
  const inputTop=(await box(edit)).top; assert.ok(last<=inputTop, 'final line can scroll fully above editor');
  const edge=await colors([[1375,rect.bottom-1],[1375,rect.bottom-5],[1439,480],[1433,480]]);
  await record('workbench-flush-single',{right:rect.right,bottom:rect.bottom,edge,last,inputTop},edge[0]===edge[1]&&edge[2]===edge[3]);
  // A narrow probe INSIDE the scrollable content records the rendered alpha ramp, not the CSS spelling.
  const wheel=async deltaY=>{const r=await box(body);await cmd('Input.dispatchMouseEvent',{type:'mouseWheel',x:r.x+90,y:r.y+100,deltaX:0,deltaY});};
  const sampleFade=async()=>{
    const rect=await evaluate(`(()=>{const b=${q(body)},p=document.createElement('i');p.setAttribute('aria-hidden','true');p.dataset.fadeSample='';b.style.position='relative';Object.assign(p.style,{position:'absolute',pointerEvents:'none',left:'60px',top:b.scrollTop+'px',height:'48px',width:'5px',zIndex:'5',background:'black'});b.append(p);return p.getBoundingClientRect().toJSON()})()`);
    try {await frame();return (await colors([1,8,22,39,45].map(y=>[rect.x+2,rect.y+y]))).map(color=>Number(color.split(',')[0]));}
    finally {await evaluate(`document.querySelector('[data-fade-sample]').remove();${q(body)}.style.removeProperty('position')`);}
  };
  await wheel(-20000); await until(`${q(body)}.scrollTop<=1`); await frame(); const top=await sampleFade();
  await wheel(230); await until(`${q(body)}.scrollTop>20`); await frame(); const scrolled=await sampleFade();
  await wheel(-20000); await until(`${q(body)}.scrollTop<=1`); await frame(); const returned=await sampleFade();
  const controlsClear=await evaluate(`['.achbit-gui-titlebar','.achbit-gui-sidebar-settings','.local-agent__composer','.composer-pet'].every(s=>getComputedStyle(document.querySelector(s)).maskImage==='none')`);
  await record('conversation-top-fades-only-after-scrolling',{top,scrolled,returned,controlsClear},top.every(v=>v<3)&&returned.every(v=>v<3)&&scrolled[0]>205&&scrolled[0]>scrolled[1]&&scrolled[1]>scrolled[2]&&scrolled[2]>scrolled[3]&&scrolled[4]<3&&controlsClear);
  await metrics(530,760); await click(read); await until(q('.local-agent--reading')); await expandInput(); await frame();
  const r=await box(pane); const samples=await colors([[r.x+r.width/2,r.top+1],[r.x+r.width/2,3]]);
  await record('workbench-flush-stacked',{right:r.right,bottom:r.bottom,samples},r.right===530&&r.bottom===760&&samples[0]===samples[1]&&await hit(chip)&&await hit(actor));
  for (const width of [1280, 390]) {
    await metrics(width,820);
    await navigate('reader-workbench',{changeOverlay:'wide', mixedChanges:'1', holdLastChange:'1', language:'zh-CN'});
    await until(`${q(chip)}?.textContent.includes('4')`);
    await click(chip);
    await until(`${q(list)}?.querySelector('.conversation-diff-counts') && ${q(list)}.querySelector('.conversation-change-file > small')?.innerText === '二进制文件'`);
    assert.equal(await evaluate(`${q(chip)}.textContent`), '已修改 4 个文件');
    await evaluate('window.releaseLastChange()');
    await until(`${q(chip)}.textContent === '已修改 4 个文件+2-2'`);
    assert.equal(await evaluate(`${q(list)}.querySelectorAll('.conversation-change-file').length`), 3);
    await click(list+' .conversation-change-more');
    await until(`document.querySelectorAll('${list} .conversation-change-file > .conversation-diff-counts').length===2`);
    assert.equal(await evaluate(`${q(chip)}.textContent`), '已修改 4 个文件+2-2');
    const rows=await evaluate(`[...${q(list)}.querySelectorAll('.conversation-change-file')].map(b=>{
      const stat=b.lastElementChild, text=b.firstElementChild;
      return {label:stat.innerText, right:stat.getBoundingClientRect().right, end:stat.lastElementChild?.getBoundingClientRect().right ?? stat.getBoundingClientRect().right,
        overlap:text.getBoundingClientRect().right>stat.getBoundingClientRect().left, overflow:b.scrollWidth>b.clientWidth};
    })`);
    await record('file-change-alignment-'+width, rows, rows.length===4 && rows.filter(row=>row.label==='二进制文件').length===2
      && rows.every(row=>!row.overlap && !row.overflow && Math.abs(row.end-rows[0].right)<1));
  }

  // Opening a new preview keeps the file tree and the empty page on the conversation canvas.
  await metrics(1710,986);
  await navigate('reader-workbench',{changeOverlay:'split',surfaceReview:'1',language:'zh-CN'});
  await until(q('.reader-tab--active'));
  await click('.reader-tabs > .reader-icon-button');
  await until(q('.reader-start'));
  const treePane='.reader-tree-panel:not([hidden])', fill='[data-ui-action="reader.controls.toggle-expanded"]';
  if (!await evaluate('!!'+q(treePane))) await click('[data-ui-action="reader.controls.toggle-tree"]');
  await until(q(treePane));
  for (const theme of ['light','dark']) {
    await evaluate(`document.documentElement.dataset.theme=${JSON.stringify(theme)}`); await frame();
    const chat=await box(view);
    const [paper]=await colors([[chat.left+16,chat.top+4]]);
    for (const state of ['split','expanded']) {
      if (state==='expanded') {
        await click(fill); await until(q('.local-agent--expanded'));
      }
      await until(`${q(treePane)}?.getBoundingClientRect().width>50 && !${q(pane)}.getAnimations({subtree:true}).some(a=>a.playState==='running')`);
      const doc=await box('.reader-panes'),tree=await box(treePane);
      const samples=await colors([doc,tree].flatMap(b=>[4,b.height*0.25].map(d=>[b.left+22,b.top+d])));
      await record('reader-start-'+state+'-'+theme,{paper,samples},samples.every(color=>color===paper));
    }
    await click(fill); await until('!'+q('.local-agent--expanded'));
  }

  // Hiding Files & Preview keeps the layout last chosen on its toolbar, even with no tabs.
  await navigate('reader-workbench', {changeOverlay:'wide', surfaceReview:'1', surfacePet:'off', language:'zh-CN'});
  await until(q(read));
  await click(read);
  await until(q('.reader-resize'));
  await click('.reader-tab--active > button:last-child');
  await until(`${q('.reader-start')} && !${q('.reader-tab')}`);
  for (const mode of ['expanded', 'split']) {
    const full = mode === 'expanded';
    const layout = full ? '.local-agent--expanded' : '.reader-resize';
    if (!await evaluate(q(layout) + ' != null')) await click(fill);
    await until(q(layout));
    await click(read);
    await until('!' + q('.local-agent--reading'));
    await click(read);
    await until(q('.local-agent--reading'));
    const restored = await evaluate(`({
      action: ${q(fill)}.ariaLabel,
      floating: !!${q('.local-agent__chat-surface--floating')},
      split: !!${q('.reader-resize')}
    })`);
    await record('reader-reopen-' + mode, restored, restored.floating === full && restored.split === !full
      && restored.action === (full ? '返回并排' : '铺满工作区'));
  }

  // The dialog stops keydown propagation. Inspect the very first result before another key can reveal its ring.
  await metrics(1350,840);
  await navigate('reader-workbench', {changeOverlay:'wide', paneMotion:'split'});
  const search = '.history-search-field input', result = '.history-search-results button';
  await until(q('.history-search-open:enabled'));
  await click('.history-search-open');
  await until(q(result));
  const focusState = (selector, face = selector) => evaluate(`(() => {
    const el = ${q(selector)}, style = getComputedStyle(${q(face)});
    return { active: document.activeElement === el, visible: el.matches(':focus-visible'),
      quiet: document.body.hasAttribute('data-quiet-focus'), ring: style.getPropertyValue('--ac-focus-ring').trim(),
      outline: style.outlineStyle, width: style.outlineWidth, color: style.outlineColor, background: style.backgroundColor };
  })()`);
  const quietField = state => state.active && state.quiet && (state.outline === 'none' || state.color === 'rgba(0, 0, 0, 0)');
  const keyboardFocus = state => state.active && state.visible && !state.quiet && !!state.ring && state.ring !== 'transparent';
  const outlined = state => keyboardFocus(state) && state.outline === 'solid' && parseFloat(state.width) >= 2
    && state.color !== 'rgba(0, 0, 0, 0)' && state.color !== state.background;
  const automatic = await focusState(search);
  await click(search);
  const pointer = await focusState(search);
  await key('ArrowDown');
  const first = await focusState(result);
  await record('history-search-first-arrow', {automatic,pointer,first}, quietField(automatic) && quietField(pointer) && outlined(first));
  await key('Escape'); await until('!' + q(search));

  // Radio segments draw focus on the visible label; the reasoning slider uses its thumb, not an input outline.
  await evaluate("window.readerWorkbench.openDocument('notes/review.md')");
  const mode = '.reader-pane:not([hidden]) .document-preview__mode input';
  const markdown = mode + '[value=markdown]', source = mode + '[value=source]';
  await until(`${q(markdown)}?.getClientRects().length && !${q(pane)}.getAnimations().some(a => a.playState === 'running')`);
  await click(markdown);
  const beforeRadio = await focusState(markdown, markdown + ' + span');
  await key('ArrowRight');
  const radio = await focusState(source, source + ' + span');
  await record('reader-radio-first-arrow', {beforeRadio,radio}, quietField(beforeRadio) && outlined(radio) && await evaluate(q(source) + '.checked'));

  await navigate('model-panel', {control:'slider'});
  const slider = '.achbit-reasoning-slider input[type=range]';
  await click('.achbit-session-model__selector');
  await until(`${q(slider)} && getComputedStyle(${q('.achbit-session-model__menu')}).opacity === '1'`);
  await click(slider);
  await until(`${q(slider)}?.getAttribute('aria-disabled') === 'false'`);
  const beforeRange = await focusState(slider);
  await key('End');
  const range = await focusState(slider);
  await record('reasoning-range-first-end', {beforeRange,range}, beforeRange.active && beforeRange.quiet && keyboardFocus(range)
    && await evaluate(`${q(slider)}.value === ${q(slider)}.max`));
}
