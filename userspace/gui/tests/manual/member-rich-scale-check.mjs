import assert from 'node:assert/strict';

export async function checkMemberRichScale({navigate,evaluate,click,until,cmd,frame,record}) {
  const roster='.project-session-members [data-history-member="helper"]';
  const body='.project-member-history';
  const close='.project-member-page button[aria-keyshortcuts="Escape"]';
  const exists=s=>'!!document.querySelector('+JSON.stringify(s)+')';
  const counts=()=>evaluate('window.echoFixture.readerBenchmark()');
  const activity='[data-attempt-anchor="delivery"]';
  const time=()=>evaluate('performance.now()');
  // The roster can already be mounted behind the closing Reader.
  const ready = `(() => {
    const item = document.querySelector(${JSON.stringify(roster)});
    const rect = item?.getBoundingClientRect();
    return rect && item.contains(document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2));
  })()`;
  const entry=async()=>{await until(ready);const t=await time();await click(roster);
    try { await until(exists(body+' '+activity)); }
    catch(e) {
      await record('member-entry-failed',{body:await evaluate("document.querySelector('.achbit-gui-context-panel')?.innerText.slice(-320)"),history:await counts()},false);
      throw e;
    }
    return Math.round(await time()-t);};
  const closePage=async()=>{await click(close);await until(exists(roster));await until(ready);};
  for (const size of [60,1200]) {
    await cmd('Emulation.setDeviceMetricsOverride',{width:1440,height:900,deviceScaleFactor:1,mobile:false});
    await navigate('send-echo',{scene:'reading-rail','member-reading':'1','member-benchmark':'1',size:String(size),delay:'150'});
    await evaluate('window.echoFixture.readingContent("project")');
    await until('document.querySelector(".project-rail-expanded [data-project-dispatch]")');
    const cold=await entry();
    await until('window.echoFixture.readerBenchmark().attemptReads>=10');
    const mounted=await evaluate('document.querySelectorAll(".project-member-history [data-attempt-id]").length');
    const table=body+' .conversation-table-scroll', graph=body+' .conversation-diagram';
    try {
      await until(exists(graph+' img'));
      // The diagram mounts a blob URL before the browser has decoded the SVG.
      await until('document.querySelector('+JSON.stringify(graph+' img')+')?.complete');
      await until(exists(graph+' [data-diagram-fallback=syntax]'));
      await until(exists(graph+' [data-diagram-fallback=oversize]'));
    } catch(e) {
      const snapshot=await evaluate(`(()=>{const b=document.querySelector(${JSON.stringify(body)});return {panels:b.querySelectorAll('figure').length,imgs:b.querySelectorAll('img').length,
        diagrams:Array.from(b.querySelectorAll('.conversation-diagram')).map(d=>d.innerText.slice(0,500)),
        begin:b.innerText.slice(0,280),end:b.innerText.slice(-280),md:b.querySelectorAll('table').length,native:window.echoFixture.readerBenchmark()}})()`);
      await record('member-rich-probe-failed',snapshot,false);
      throw e;
    }
    assert.equal(await evaluate('document.querySelectorAll('+JSON.stringify(graph)+').length'),3);
    assert.equal((await evaluate('document.querySelectorAll('+JSON.stringify(graph+' [data-conversation-pending]')+').length')),0);
    assert.ok(await evaluate('document.querySelector('+JSON.stringify(graph+' img')+').naturalWidth>0'));
    assert.equal(await evaluate('document.querySelector('+JSON.stringify(table)+').querySelectorAll("thead th").length'),10);
    assert.equal(await evaluate('document.querySelector('+JSON.stringify(table)+').querySelectorAll("tbody tr").length'),7);
    assert.match(await evaluate('document.querySelector('+JSON.stringify(body)+').innerText'),/图表后正文仍可阅读/);
    if(size===1200){
      await cmd('Emulation.setDeviceMetricsOverride',{width:690,height:900,deviceScaleFactor:1,mobile:false});await frame();
      const widths=await evaluate(`(()=>{const t=document.querySelector(${JSON.stringify(table)}), b=document.querySelector(${JSON.stringify(body)}),e=document.documentElement;
        t.scrollIntoView({block:"center"});t.scrollLeft=t.scrollWidth;
        return {table:[t.clientWidth,t.scrollWidth,t.scrollLeft],reader:[b.clientWidth,b.scrollWidth],window:[e.clientWidth,e.scrollWidth]};})()`);
      assert.ok(widths.table[1]>widths.table[0]+100 && widths.table[2]>100,JSON.stringify(widths));
      assert.ok(widths.reader[1]<=widths.reader[0]+1 && widths.window[1]<=widths.window[0]+1,JSON.stringify(widths));
      await record('member-table-narrow-boundaries',widths,true);
      await cmd('Emulation.setDeviceMetricsOverride',{width:1440,height:900,deviceScaleFactor:1,mobile:false});await frame();
      await evaluate('document.querySelector('+JSON.stringify(graph)+').scrollIntoView({block:"center"})');
      await record('member-mermaid-valid-fallback',{figures:3,rendered:1,statuses:2},true);
    }
    const first=await counts();
    assert.equal(first.firstPageTasks,20);
    assert.ok(first.firstPageBytes<100000, JSON.stringify(first));
    const older=body+' [data-member-history-earlier]';
    await until(exists(older));
    await closePage();
    const before=await counts();
    const warm=await entry();
    await until('window.echoFixture.readerBenchmark().unchanged>'+before.unchanged);
    const after=await counts();
    assert.equal(after.returnedTasks,0);
    assert.ok(after.historyBytes<700);
    const target=after.olderPages;
    for(let i=0;i<6 && (await counts()).olderPages===target;i++) {
      await evaluate('document.querySelector('+JSON.stringify(older)+')?.click()');
      await frame();
    }
    await until('window.echoFixture.readerBenchmark().olderPages>'+target);
    await evaluate('window.echoFixture.changeMemberReceipt()');
    await until('document.querySelector(".project-member-history").textContent.includes("回执版本 1")');
    const fresh=await counts();
    await record('member-history-scale-'+size,{size,coldMs:cold,reopenMs:warm,mounted,initialHistoryBytes:first.firstPageBytes,
      initialSummaryReads:first.memberReads,initialAttemptReads:first.attemptReads,reopenSummaryReads:after.memberReads-before.memberReads,
      reopenAttemptReads:after.attemptReads-before.attemptReads,refreshSummaryReads:fresh.memberReads-after.memberReads,syntheticRtt:150},true);
    await closePage();
    await evaluate('window.echoFixture.slowMember(900)');
    const start=(await counts()).memberReads;
    await click(roster);await until('window.echoFixture.readerBenchmark().memberReads>'+start);
    const cancellations=(await counts()).cancelled;
    await closePage();
    await until('window.echoFixture.readerBenchmark().cancelled>'+cancellations);
    assert.equal(await evaluate(exists(body)),false);
    if(size===1200) await record('member-aborts-navigation-read',{cancelled:true,noLateBody:true},true);
  }
}
