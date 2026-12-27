import assert from 'node:assert/strict';

export async function checkDiffLayout({ navigate, cmd, evaluate, until, frame, click, record }) {
  const root = '.reader-pane:not([hidden]) .reader-diff';
  const expand = '.local-agent__header-actions [data-ui-action$="toggle-expanded"]';
  const mode = async value => {
    await evaluate(`readerWorkbench.setDiffLayout('${value}')`);
    await until(`document.querySelectorAll('${root} .cm-editor').length===${value==='inline'?1:2}`);
  };
  const open = async (diffExample, language = 'zh-CN') => {
    await navigate('reader-workbench', {language,diffExample});
    await until("document.querySelector('.reader-tab--active [role=tab]')");
    if (language === 'en-US') await evaluate("document.documentElement.dataset.theme='dark'");
    await evaluate('readerWorkbench.openDiff()');
    try {
      await until(`document.querySelectorAll('${root} .cm-editor').length===1`);
      assert.equal(await evaluate(`document.querySelector('${root} [role=radiogroup]')`), null);
    } catch (e) {
      await record('diff-open-failed',await evaluate("({body:document.body.innerText.slice(0,480),reads:readerWorkbench.changeReads()})"),false);
      throw e;
    }
  };
  const size = async width => {
    await cmd('Emulation.setDeviceMetricsOverride', {width, height:850, deviceScaleFactor:1, mobile:false}); await frame();
  };
  await size(1600);
  await open('changes');
  await click(expand); await frame();
  const details = () => evaluate(`(() => {
    const pane=document.querySelector('${root}'), node=s=>pane.querySelector(s);
    const removed = node('.cm-deletedChunk .cm-deletedText, .cm-merge-a .cm-changedText');
    const added = node('.cm-merge-b .cm-changedText');
    const sign=s=>getComputedStyle(node(s),'::before').content;
    return {sides:pane.querySelectorAll('.cm-editor').length, removed:removed?.textContent, added:added?.textContent,
      font:getComputedStyle(node('.cm-scroller')).fontFamily, collapsed:node('.cm-collapsedLines')?.innerText,
      minus:sign('div.cm-deletedLine,.cm-merge-a .cm-changedLine'),plus:sign('.cm-merge-b .cm-changedLine'),
      mixed: pane.textContent.includes('背景模糊 Blur'),
      flat:[added,removed].every(el=>el && getComputedStyle(el).backgroundImage==='none'),
      partial:[added,removed].every(el=>el && getComputedStyle(el).backgroundColor!=='rgba(0, 0, 0, 0)'),
      whole:[...pane.querySelectorAll('.cm-merge-b .cm-changedLine')].filter(el=>el.textContent.includes('font-family:')).map(el=>
        [...el.querySelectorAll('.cm-changedText')].every(mark=>getComputedStyle(mark).backgroundColor==='rgba(0, 0, 0, 0)')),
      reads:readerWorkbench.changeReads(), overflow:pane.scrollWidth-pane.clientWidth,
      editable:!!node('[contenteditable="true"].cm-content')};
  })()`);
  for(const layout of ['inline','split']) {
    if(layout==='split') await mode(layout);
    await frame();
    const view=await details();
    await record('diff-'+layout,view,view.sides===(layout==='split'?2:1) && view.reads===1 && !view.editable &&
      view.font.includes('monospace') && view.mixed && view.flat && view.minus.includes('−') && view.plus.includes('+') &&
      view.partial && view.whole.length===1 && view.whole[0] && view.added!==view.removed && view.collapsed.includes('未更改') && view.overflow===0);
  }
  await click(root+' .reader-diff__toolbar button:last-child');
  await until(`document.querySelector('${root} .cm-merge-b .cm-diff-target')?.textContent.includes('20px')`);
  await click(root+' .reader-diff__previous');
  await until(`document.querySelector('${root} .cm-merge-b .cm-diff-target')?.textContent.includes('blur')`);
  const alignment=await evaluate(`[...document.querySelectorAll('${root} .cm-diff-target')].map(el => {
    const text = document.createRange(); text.selectNodeContents(el);
    return text.getBoundingClientRect().left-el.getBoundingClientRect().left;
  })`);
  assert.equal(alignment.length,2);
  assert.ok(Math.abs(alignment[0]-alignment[1])<1,JSON.stringify(alignment));
  await click(root+' .cm-merge-a .cm-collapsedLines');
  await until(`[...document.querySelectorAll('${root} .cm-content')].every(el=>el.innerText.includes('neutral'))`);
  const middle = () => evaluate(`(() => {
    const pane=document.querySelector('${root}'), view=pane.querySelector('.cm-merge-b');
    const scroller=pane.querySelector('.cm-mergeView') ?? view.querySelector('.cm-scroller');
    const box=scroller.getBoundingClientRect(), mid=box.y+box.height/2;
    return [...view.querySelectorAll('.cm-lineNumbers .cm-gutterElement')].find(el=>{
      const r=el.getBoundingClientRect();
      return r.y<=mid && r.bottom>=mid;
    })?.textContent;
  })()`);
  await frame();
  const before = Number(await middle());
  await mode('inline'); await frame();
  const after = Number(await middle());
  assert.ok(await evaluate(`document.querySelector('${root} .cm-content').textContent.includes('neutral')`));
  await record('diff-reading-position',{before,after}, Math.abs(before-after)<=1);
  await click(root+' .reader-diff__toolbar button:last-child');
  await until(`document.querySelector('${root} .cm-merge-b .cm-diff-target')?.textContent.includes('20px')`);
  assert.equal((await details()).reads,1);
  await size(700);
  await record('diff-narrow',await details(),(await details()).overflow===0);
  await size(1280);
  await open('changes','en-US');
  assert.match((await details()).collapsed,/unchanged lines/);
  assert.ok((await details()).mixed);
  await record('diff-dark-english',await details(),await evaluate(`document.querySelector('${root} .cm-editor').classList.contains('cm-merge-b') && document.documentElement.dataset.theme==='dark'`));
  // Change only the code role, independently of the UI label size and system monospace stack.
  await evaluate(`document.documentElement.style.setProperty('--ac-font-code', 'Courier, monospace');
    document.documentElement.style.setProperty('--ac-font-code-size', '16px')`);
  for (const layout of ['inline', 'split']) {
    await mode(layout);
    await frame();
    const fonts = await evaluate(`Array.from(document.querySelectorAll('${root} .cm-scroller'), element => {
      const { fontFamily, fontSize, lineHeight } = getComputedStyle(element);
      return { fontFamily, fontSize, lineHeight };
    })`);
    await record('diff-code-font-' + layout, fonts, fonts.length === (layout === 'split' ? 2 : 1)
      && fonts.every(style => style.fontFamily === 'Courier, monospace' && style.fontSize === '16px'
        && Math.abs(parseFloat(style.lineHeight) - 16 * 1.6) < .01));
  }
  for(const example of ['add','remove','equal']) {
    await open(example);
    const changed = await evaluate(`!!document.querySelector('${root} .cm-changedLine, ${root} .cm-deletedChunk')`);
    assert.equal(changed,example!=='equal');
    if (example==='remove') {
      const removedLines = () => evaluate(`(() => {
        const pane=document.querySelector('${root}'), split=pane.querySelector('.cm-mergeView');
        const box=(split ?? pane.querySelector('.cm-scroller')).getBoundingClientRect();
        const rows=split ? pane.querySelectorAll('.cm-merge-a .cm-lineNumbers .cm-gutterElement')
          : pane.querySelectorAll('div.cm-deletedLine');
        return Array.from(rows,(el,i)=>{
          const r=el.getBoundingClientRect();
          return r.height>0 && r.bottom>box.top && r.top<box.bottom && getComputedStyle(el).visibility==='visible'
            ? (split ? Number(el.textContent) : i+1) : 0;
        }).filter(Boolean);
      })()`);
      assert.equal((await removedLines())[0],1);
      await evaluate(`(() => {const s=document.querySelector('${root} .cm-scroller');s.scrollTop=(s.scrollHeight-s.clientHeight)/2})()`);
      await frame();
      const start=await removedLines(), line=start[Math.floor(start.length/2)];
      assert.ok(line>100 && line<230);
      await mode('split'); await frame(); await frame();
      const split=await removedLines();
      await mode('inline'); await frame(); await frame();
      const back=await removedLines();
      await record('diff-removed-reading-position',{line,split,back},split.includes(line) && back.includes(line));
      for (const button of ['button:last-child','.reader-diff__previous']) {
        await evaluate(`document.querySelector('${root} .cm-scroller').scrollTop=2200`);
        await frame();
        await click(root+' .reader-diff__toolbar '+button);
        await frame();
        assert.equal((await removedLines())[0],1,'whole-file deletion navigation reveals its first line');
      }
    }
    for (const layout of ['inline','split']) {
      if (layout==='split') await mode('split');
      assert.equal(await evaluate(`document.querySelectorAll('${root} .cm-editor').length`), layout==='inline'?1:2);
      if (example==='equal') continue;
      await frame();
      const paint=await evaluate(`(() => {
        const pane=document.querySelector('${root}');
        const active=s=>[...pane.querySelectorAll(s)].filter(el=>el.offsetHeight>0 && getComputedStyle(el).visibility!=='hidden');
        const added=active('.cm-merge-b .cm-changedLine'), removed=active('.cm-merge-a .cm-changedLine,.cm-deletedChunk');
        const visible=[...added,...removed];
        return { added:added.length, removed:removed.length,
          filled:visible.every(el=>getComputedStyle(el).backgroundColor!=='rgba(0, 0, 0, 0)'),
          double:active('.cm-changedText,.cm-deletedText').some(el=>getComputedStyle(el).backgroundColor!=='rgba(0, 0, 0, 0)' || getComputedStyle(el).backgroundImage!=='none') };
      })()`);
      await record('diff-'+example+'-'+layout,paint,paint.filled && !paint.double &&
        (example==='add' ? paint.added>0 && !paint.removed : paint.removed>0 && !paint.added));
    }
  }
}

export async function checkChangeReview({ navigate, cmd, evaluate, until, click, key, frame, record }) {
  const card = '.conversation-changes--round';
  const toolbar = '.reader-pane:not([hidden]) .reader-diff__toolbar';
  const editor = '.reader-pane:not([hidden]) .reader-diff .cm-editor';
  const count = () => evaluate(`document.querySelectorAll('${card} .conversation-change-file').length`);
  const review = `document.querySelector('${card} .conversation-review-changes')`;
  const background = `getComputedStyle(${review}).backgroundColor`;
  const headerBackground = `getComputedStyle(document.querySelector('${card} .conversation-changes-header')).backgroundColor`;
  const transparent = 'rgba(0, 0, 0, 0)';
  const copyButton = `[...document.querySelectorAll('.local-agent__message-actions .conversation-copy-button')].at(-1)`;
  const hover = async (selector, label, reference) => {
    const target = selector ? `document.querySelector('${card} ${selector}')` : copyButton;
    const isReview = selector === '.conversation-review-changes';
    const isHeading = selector === '.conversation-changes-heading';
    const rest = await evaluate(`getComputedStyle(${target}).backgroundColor`);
    const point = await evaluate(`(() => {const r=${target}.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
    await cmd('Input.dispatchMouseEvent', { type:'mouseMoved', ...point });
    await until(`${target}.matches(':hover') && !${target}.getAnimations().length`);
    const color = await evaluate(`getComputedStyle(${target}).backgroundColor`);
    const header = await evaluate(headerBackground);
    // The heading paints the header. The raised review button owns its own hover and focus feedback.
    const active = isHeading ? header : color;
    await record('change-hover-'+label, { rest, color, header }, active !== transparent
      && (isHeading ? color : header) === transparent
      && (isReview ? rest !== transparent && color !== rest : rest === transparent && (!reference || active === reference)));
    await cmd('Input.dispatchMouseEvent', { type:'mouseMoved', x:1, y:1 });
    await until(`getComputedStyle(${target}).backgroundColor===${JSON.stringify(rest)} && ${headerBackground}==='${transparent}'`);
    return active;
  };
  async function checkChangeTab(width, mixed, language, diffLabel) {
    const scenario = width + '-' + language;
    await cmd('Emulation.setDeviceMetricsOverride',{width, height:850, deviceScaleFactor:1,mobile:false});
    await navigate('reader-workbench', { language, changeOverlay:'wide', settledChanges:1, ...(mixed?{mixedChanges:1}:{}) });
    await until(`document.querySelector('${card} .conversation-change-more')`);
    await evaluate(`document.querySelector('${card}').scrollIntoView({block:'center'})`);
    await until(`document.querySelectorAll('${card} .conversation-change-file .conversation-diff-counts, ${card} .conversation-change-file small').length===3`);
    const stats = () => evaluate(`(() => {
      const el=document.querySelector('${card}'), stats=el.querySelector('.conversation-changes-stats'), row=el.querySelector('.conversation-change-path');
      const style=getComputedStyle(el), review=el.querySelector('.conversation-review-changes');
      return {unframed:style.borderWidth==='0px' && style.boxShadow==='none' && style.backgroundColor==='rgba(0, 0, 0, 0)',
        reviewBackground:getComputedStyle(review).backgroundColor,
        title:el.querySelector('strong').innerText, stats:stats.innerText, line:row.textContent, shown:el.querySelectorAll('.conversation-change-file').length,
        labels:stats.querySelectorAll('small').length, overflow:el.scrollWidth-el.clientWidth,
        colors:getComputedStyle(row.firstChild).color!==getComputedStyle(row.lastChild).color, review:!!el.querySelector('.conversation-review-changes')};
    })()`);
    const start=await stats();
    const binaryLabel = language === 'zh-CN' ? '另含 2 个二进制文件' : 'Plus 2 binary files';
    const expectedStats = mixed ? '+1-1' + binaryLabel : '+3-3';
    await record('change-card-'+scenario,start,start.unframed && start.review && start.colors && start.overflow===0 && start.shown===3
      && start.labels===(mixed?1:0) && start.stats.replace(/\s/g, '')===expectedStats.replace(/\s/g, '')
      && start.reviewBackground!==transparent);
    if (!mixed) {
      const reference = await hover(null, 'toolbar-'+language);
      await hover('.conversation-review-changes', 'review-'+language);
      await hover('.conversation-changes-heading', 'heading-'+language, reference);
      await hover('.conversation-change-file', 'file-'+language, reference);
      await hover('.conversation-change-more', 'more-'+language, reference);
    }
    await click(card+' .conversation-change-more');
    await until(`document.querySelectorAll('${card} .conversation-change-file .conversation-diff-counts, ${card} .conversation-change-file small').length===${mixed?4:7}`);
    const all=await stats();
    await record('change-expanded-'+scenario,all,all.unframed && all.shown===(mixed?4:7) && all.labels===(mixed?1:0) && !all.overflow);
    await click(card+' .conversation-change-more');
    assert.equal(await count(),3);
    await evaluate("readerWorkbench.setDiffLayout('split')");
    await click(card+' .conversation-review-changes');
    await until(`document.querySelector('${toolbar} select')`);
    if (mixed) await until("document.querySelector('.conversation-diff-binary')");
    else await until(`document.querySelectorAll('${editor}').length===2`);
    await evaluate(`(() => {const el=document.querySelector('${toolbar} select');el.selectedIndex=1;el.dispatchEvent(new Event('change',{bubbles:true}))})()`);
    await until(`document.querySelectorAll('${editor}').length===2 && document.querySelector('${toolbar} select').selectedIndex===1`);
    await frame();
    const tabs = await evaluate(`({labels:[...document.querySelectorAll('.reader-tab [role=tab]')].map(e=>e.innerText),file:document.querySelector('${toolbar} select').title,
      path:document.querySelector('${editor} .cm-content').textContent})`);
    await record('change-review-'+scenario,tabs,tabs.labels.length===2 && tabs.labels[0]==='Agent.md' && tabs.labels[1].endsWith(diffLabel) &&
      tabs.labels[1].includes(mixed?'index.html':'AchbitWorkbenchLayout.tsx') && tabs.file.endsWith(mixed?'index.html':'AchbitWorkbenchLayout.tsx') && tabs.path.includes(mixed?'index.html':'AchbitWorkbenchLayout.tsx'));
  }
  for (const [width, mixed] of [[1240,false],[690,true]]) {
    await checkChangeTab(width, mixed, 'zh-CN', '· 差异');
    await checkChangeTab(width, mixed, 'en-US', '· diff');
  }
  await navigate('reader-workbench', { language:'en-US', changeOverlay:'wide', settledChanges:1 });
  await until(review);
  await evaluate(`document.documentElement.dataset.theme='dark'; ${review}.scrollIntoView({block:'center'})`);
  await hover(null, 'toolbar-dark');
  const darkReference = await hover('.conversation-review-changes', 'dark');
  const rest = await evaluate(background);
  await record('change-rest-dark',rest,rest !== transparent && rest !== darkReference);
  await evaluate(`document.querySelector('${card} .conversation-changes-heading').focus()`);
  await key('Tab');
  await until(`${review}.matches(':focus-visible') && !${review}.getAnimations().length`);
  const focused = await evaluate(background);
  const focusedHeader = await evaluate(headerBackground);
  await record('change-focus-dark', { focused, header: focusedHeader }, focused === darkReference && focusedHeader === transparent
    && await evaluate(`document.activeElement===${review}`));
}
