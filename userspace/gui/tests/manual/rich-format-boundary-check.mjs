// Real built-in renderer inside a narrow pane of a desktop viewport, not a CSS rule check.
export async function checkRichFormatBoundaries({ navigate, evaluate, cmd, until, frame, record }) {
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1200, height: 820, deviceScaleFactor: 1, mobile: false });
  await navigate('content-image-export', { readingTables: '1' });
  await until(`document.querySelectorAll('#reading-tables table').length===2`);
  for (const width of [820, 390]) {
    await evaluate(`document.querySelector('#reading-tables').style.width='${width}px'`);
    await frame();
    const data = await evaluate(`(() => {
      const pane=document.querySelector('#reading-tables'), [short,wide]=pane.querySelectorAll('.conversation-table-scroll');
      const lines=cell=>{const range=document.createRange();range.selectNodeContents(cell);return range.getClientRects().length};
      const flat=[...pane.querySelectorAll('table,th,td')].every(el=>{
        const s=getComputedStyle(el);
        return s.borderTopWidth==='0px' && s.borderLeftWidth==='0px' && s.borderRightWidth==='0px'
          && s.borderBottomWidth===(el.matches('th,tbody tr:not(:last-child) td')?'1px':'0px');
      });
      return { width:pane.clientWidth, overflow:pane.scrollWidth-pane.clientWidth,
        short:short.scrollWidth-short.clientWidth, wide:wide.scrollWidth-wide.clientWidth,
        header:wide.querySelector('th').textContent, headings:[...pane.querySelectorAll('th')].map(lines),
        result:lines(short.querySelector('td:last-child')), alignment:getComputedStyle(wide.querySelector('td:nth-child(3)')).textAlign,
        trailing:wide.querySelector('tbody tr:last-child td:last-child').innerText, flat };
    })()`);
    await record('reading-tables-'+width,data,data.width===width && !data.overflow && data.flat && data.short===0
      && data.headings.length===7 && data.headings.every(n=>n===1) && data.header==='退房原因分类'
      && data.alignment==='right' && data.trailing==='需要进一步确认。'
      && (width===820 ? data.wide===0 && data.result===1 : data.wide>0));
  }
  await navigate('content-image-export', { boundaries: '1' });
  await until('document.querySelector("#rich-boundary .katex annotation") && document.querySelector("#rich-boundary tbody td")');
  await evaluate('document.fonts.ready.then(() => true)'); await frame();
  const math = await evaluate(`(() => {
    const pane = document.querySelector('#rich-boundary .local-agent__body'), equation = pane.querySelector('.katex');
    let scroller = equation.querySelector('.katex-html');
    while (scroller && scroller.closest('.conversation-markdown') && !(scroller.scrollWidth > scroller.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(scroller).overflowX))) scroller = scroller.parentElement;
    if (scroller?.closest('.conversation-markdown')) scroller.scrollLeft = scroller.scrollWidth;
    return { pane: pane.clientWidth, extent: pane.scrollWidth, local: scroller?.closest('.conversation-markdown') ? scroller.scrollLeft : 0,
      source: equation.querySelector('annotation').textContent.length, trailing: pane.querySelector('strong').textContent === 'END' };
  })()`);
  const point = await evaluate(`(() => {
    const row = document.querySelector('#rich-boundary tbody tr'); row.scrollIntoView({block:'center'});
    const b = row.cells[0].getBoundingClientRect(), v = row.closest('.conversation-table-scroll');
    return { x:v.getBoundingClientRect().left+v.clientWidth/2, y:b.top+12, deltaX:v.scrollWidth+1 };
  })()`);
  await cmd('Input.dispatchMouseEvent', { type:'mouseWheel', ...point, deltaY:0 });
  await until('document.querySelector("#rich-boundary .conversation-table-scroll").scrollLeft > 0'); await frame();
  const table = await evaluate(`(() => {
    const v = document.querySelector('#rich-boundary .conversation-table-scroll'), row = v.querySelector('tbody tr'), last = row.cells[row.cells.length-1];
    const b = last.getBoundingClientRect(), button = document.querySelector('#rich-boundary footer button'), n = button.getBoundingClientRect();
    return { columns:row.cells.length, end:Math.abs(v.scrollLeft+v.clientWidth-v.scrollWidth)<=2,
      lastHit:last.contains(document.elementFromPoint(b.left+b.width/2,b.top+12)), lastValue:last.textContent==='LAST',
      neighborHit:button.contains(document.elementFromPoint(n.left+n.width/2,n.top+n.height/2)) };
  })()`);
  await record('rich-content-narrow-pane-boundaries', { math, table }, math.extent<=math.pane+1 && math.local>0 && math.source>400 && math.trailing && table.columns===6 && table.end && table.lastHit && table.lastValue && table.neighborHit);

  await navigate('content-image-export', { wide: '1', capture: '1' });
  await until('document.querySelector("#table tbody tr:last-child td:last-child")?.textContent === "LAST"');
  const left = await evaluate(`(() => {
    const viewport = document.querySelector('#table .conversation-table-scroll');
    viewport.scrollLeft = viewport.scrollWidth;
    document.querySelector('#table .content-image-action button').click();
    return viewport.scrollLeft;
  })()`);
  // Keep the normal interaction deadline for starting the export. Wait for the fixture's
  // save event or rendered error while the browser rasterizes the full 128-column table.
  await until('document.querySelector("#table .content-image-action button")?.getAttribute("aria-busy")==="true" || window.imageExportFixture.saved.length || document.querySelector("#table [role=alert]")');
  // Allow the fixture's 30s deadline or its original error to reach the runner.
  await evaluate('window.imageExportFixture.waitForTableExport()', 35_000);
  const png = await evaluate(`(async () => {
    const viewport = document.querySelector('#table .conversation-table-scroll'), table = viewport.querySelector('table');
    const file = window.imageExportFixture.saved.at(-1);
    if (!file) throw Error(document.querySelector('#table [role=alert]').innerText);
    const image = await createImageBitmap(file.blob);
    const canvas = document.createElement('canvas'), ctx = canvas.getContext('2d', {willReadFrequently:true});
    const sx = image.width / table.scrollWidth, sy = image.height / table.scrollHeight;
    const hasText = (cell, end = false) => {
      const w = Math.min(128, Math.floor((cell.offsetWidth - 6) * sx)), h = Math.floor((cell.offsetHeight - 6) * sy);
      const x = end ? (cell.offsetLeft + cell.offsetWidth - 3) * sx - w : (cell.offsetLeft + 3) * sx;
      ctx.drawImage(image, x, (cell.offsetTop + 3) * sy, w, h, 0, 0, w, h);
      const pixels = ctx.getImageData(0, 0, w, h).data;
      return pixels.some((red, i) => i % 4 === 0 && red < 140 && pixels[i + 3] > 200);
    };
    const cells = Array.from(table.querySelectorAll('th,td'));
    const result = {type:file.blob.type, width:image.width, height:image.height, source:table.scrollWidth,
      cells:cells.length, blank:cells.filter(cell => !hasText(cell)).length, tail:hasText(table.rows[1].cells[0], true),
      retained:${left} > 0 && ${left} === viewport.scrollLeft};
    image.close();
    return result;
  })()`);
  await record('table-png-128-columns', png, png.type === 'image/png' && png.source > 32768 &&
    png.width > 0 && png.height > 0 && png.cells === 128 * 21 && !png.blank && png.tail && png.retained);

  await navigate('content-image-export', { replies: '1' });
  await until('document.querySelectorAll("[data-reply] table").length === 4');
  await frame();
  const replies = await evaluate(`(() => {
    const views = Array.from(document.querySelectorAll('[data-reply]'), pane => {
      const md = pane.querySelector('.conversation-markdown'), style = getComputedStyle(md);
      const size = parseFloat(style.fontSize), scroller = md.querySelector('.conversation-table-scroll');
      const read = selector => getComputedStyle(md.querySelector(selector));
      const code = read('h3 code');
      return { surface: pane.dataset.reply, family: style.fontFamily, size, leading: parseFloat(style.lineHeight)/size,
        codeBackground: code.backgroundColor, radius: parseFloat(code.borderRadius)/parseFloat(code.fontSize), weight: code.fontWeight,
        emphasis: parseFloat(read('p strong').fontSize), heading: read('h3').display, code: parseFloat(code.fontSize)/size,
        gap: parseFloat(read('li + li').marginTop)/size, table: parseFloat(read('table').fontSize)/size,
        fits: pane.scrollWidth <= pane.clientWidth + 1 && md.scrollWidth <= md.clientWidth + 1
          && scroller.scrollWidth > scroller.clientWidth };
    });
    const documentBody = document.querySelector('.document-preview__markdown .conversation-markdown');
    const doc = getComputedStyle(documentBody);
    const reference = document.createElement('span');
    reference.style.backgroundColor = 'color-mix(in srgb, var(--ac-foreground-strong) 9.5%, transparent)';
    documentBody.append(reference);
    const background = getComputedStyle(reference).backgroundColor;
    reference.remove();
    return { views, background, documentLeading:parseFloat(doc.lineHeight)/parseFloat(doc.fontSize),
      documentCodeBackground: getComputedStyle(documentBody.querySelector('h3 code')).backgroundColor };
  })()`);
  await record('reply-typography', replies, replies.views.length === 4 && replies.views.every(view =>
    view.family === 'serif' && view.size === 17 && Math.abs(view.leading - 1.65) < .01 && view.emphasis === view.size
    && view.heading === 'block' && Math.abs(view.code - 1.1 * .92) < .01 && Math.abs(view.gap - .03) < .01
    && view.weight === '600' && Math.abs(view.radius - .44) < .01 && view.codeBackground === replies.background
    && view.codeBackground === replies.documentCodeBackground
    && Math.abs(view.table - .94) < .01 && view.fits) && Math.abs(replies.documentLeading - 1.72) < .01);

  await navigate('content-image-export', {replies: 'stress'});
  await until('document.querySelectorAll("[data-reply] tbody tr").length === 4');
  await evaluate('document.fonts.ready.then(() => true)'); await frame();
  const stress = await evaluate(`(() => {
    const {icons, label, paragraphs, sourceLength} = window.replyStress;
    const page = document.documentElement;
    const readyMs = Math.round(performance.now());
    const views = Array.from(document.querySelectorAll('[data-reply]'), pane => {
      const md = pane.querySelector('.conversation-markdown');
      const [first, ...body] = md.querySelectorAll(':scope > p');
      const heading = md.querySelector('h3'), table = md.querySelector('.conversation-table-scroll');
      const cells = table.querySelector('tbody tr').cells, last = cells[cells.length-1];
      return {surface: pane.dataset.reply, width: pane.clientWidth,
        fits: [pane, md, first, heading].every(e => e.scrollWidth <= e.clientWidth + 1),
        icons: first.textContent === icons, label: heading.textContent === label && cells[0].textContent === label,
        columns: cells.length, tableWidth: table.scrollWidth, finalValue: last.textContent,
        lines: body.length, exact: body.length === paragraphs.length && body.every((p,i) => p.textContent === paragraphs[i])};
    });
    return {readyMs, sourceLength, views, pageWidth: page.clientWidth, pageExtent: page.scrollWidth};
  })()`);
  // Wait for the sticky-column observer after each scroll before checking hit targets.
  for (const view of stress.views) {
    const scroll = async selector => {
      const target = JSON.stringify('[data-reply="' + view.surface + '"] .conversation-markdown ' + selector);
      await evaluate(`document.querySelector(${target}).scrollIntoView({block:'center',inline:'end'})`);
      await frame();
      return evaluate(`(() => {
        const element = document.querySelector(${target}), box = element.getBoundingClientRect();
        const x = box.left + box.width / 2, y = (Math.max(0,box.top) + Math.min(innerHeight,box.bottom)) / 2;
        const scroller = element.closest('.conversation-table-scroll');
        return element.contains(document.elementFromPoint(x,y)) && (!scroller ||
          scroller.scrollLeft > 0 && Math.abs(scroller.scrollLeft + scroller.clientWidth - scroller.scrollWidth) <= 2);
      })()`);
    };
    view.lastColumn = await scroll('tbody td:last-child');
    view.lastParagraph = await scroll('> p:last-child');
    view.firstParagraph = await scroll('> p:first-child');
  }
  await record('reply-large-content', stress, stress.pageExtent <= stress.pageWidth + 1 && stress.sourceLength > 100000
    && stress.views.length === 4 && stress.views.every(v => v.fits && v.icons && v.label && v.exact && v.lines === 1500
      && v.columns === 48 && v.finalValue === 'Value 48' && v.tableWidth > v.width * 10
      && v.lastColumn && v.lastParagraph && v.firstParagraph));

  // Platform emulation checks layout parity, not native font rasterization.
  const userAgent = await evaluate('navigator.userAgent');
  try {
    for (const platform of ['Win32', 'MacIntel', 'Linux x86_64']) {
      await cmd('Emulation.setUserAgentOverride', { userAgent, platform });
      await navigate('messages', { 'code-spacing': '1', width: 'narrow' });
      await until(`document.querySelector('.local-agent__transcript li > .conversation-code')`);
      const layout = await evaluate(`(() => {
        const block = document.querySelector('.local-agent__transcript li > .conversation-code');
        const md = block.closest('.conversation-markdown'), size = parseFloat(getComputedStyle(md).fontSize);
        const style = getComputedStyle(block), topLevel = md.querySelector(':scope > .conversation-code');
        const [before, after] = block.parentElement.querySelectorAll(':scope > code');
        const box = block.getBoundingClientRect(), chip = getComputedStyle(before);
        return { above: parseFloat(style.marginTop) / size, below: parseFloat(style.marginBottom) / size,
          clear: before.getBoundingClientRect().bottom < box.top && after.getBoundingClientRect().top > box.bottom,
          weight: chip.fontWeight, emphasis: getComputedStyle(md.querySelector('strong')).fontWeight,
          code: parseFloat(chip.fontSize) / size, radius: parseFloat(chip.borderRadius) / parseFloat(chip.fontSize),
          padding: parseFloat(chip.paddingLeft) / parseFloat(chip.fontSize), vertical: chip.paddingTop,
          background: chip.backgroundColor,
          outside: parseFloat(getComputedStyle(topLevel).marginTop) / size };
      })()`);
      await record('chat-code-spacing-' + platform.split(' ')[0], layout, Math.abs(layout.above - .35) < .01
        && Math.abs(layout.below - .35) < .01 && Math.abs(layout.outside - .8) < .01 && layout.clear
        && layout.weight === '400' && layout.emphasis === '500' && Math.abs(layout.code - .92) < .01
        && Math.abs(layout.radius - .44) < .01 && Math.abs(layout.padding - .4) < .01
        && layout.vertical === '0px' && layout.background === replies.background);
    }
  } finally {
    await cmd('Emulation.setUserAgentOverride', { userAgent: '' });
  }
}
