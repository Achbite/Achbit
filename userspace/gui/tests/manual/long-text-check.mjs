import assert from 'node:assert/strict';

// A single committed reply exercises the deferred parser, the real transcript and an archived preview.
export async function checkLongText(driver) {
  for (const language of ['zh-CN', 'en-US']) await checkReply(driver, language);
}

// Run in the archived document. A scrollbar can wrap one more line, resize the
// frame and disappear again, so one complete-looking frame is insufficient.
async function scoreLayouts() {
  await document.fonts.ready;
  await new Promise(resolve => setTimeout(resolve, 300));
  const root = document.documentElement;
  const meter = document.querySelector('#states meter'), label = meter.closest('label');
  const measure = el => {
    const { x, y, width, height } = el.getBoundingClientRect();
    const visible = el.checkVisibility({ checkOpacity: true }) && width > 0 && height > 0 && x >= -1 && y >= -1 &&
      x + width <= root.clientWidth + 1 && y + height <= root.clientHeight + 1 &&
      el.contains(document.elementFromPoint(x + width / 2, y + height / 2));
    return { x, y, width, height, visible };
  };
  const layouts = new Map();
  for (let i = 0; i < 25; i++) {
    await new Promise(requestAnimationFrame);
    const layout = {
      width: innerWidth, height: innerHeight, contentWidth: root.clientWidth,
      overflowY: root.scrollHeight - root.clientHeight, scrollY,
      label: measure(label), meter: measure(meter),
    };
    layouts.set(JSON.stringify(layout), layout);
  }
  return { layouts: [...layouts.values()], text: label.innerText, score: meter.value };
}

async function checkReply({ navigate, evaluate, until, frame, cmd, click, key, frameContent, record: snapshot }, language) {
  const record = (name, actual, pass) => snapshot(name + '-' + language, actual, pass);
  const answer = '[data-message-id="answer"] .conversation-markdown';
  const inline = answer + ' .interactive-preview--inline';
  const reader = '.local-agent__reader:not([hidden]) .reader-pane:not([hidden]) .interactive-preview--reader';
  const inspect = fn => evaluate(`(${fn})(document.querySelector('${answer}'))`);
  const reveal = async selector => {
    await evaluate(`document.querySelector('${answer} ${selector}').scrollIntoView({ block: 'center' })`);
    await frame();
  };
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await navigate('reader-workbench', { artifactOpening: 'long-text', language });
  await until(`document.querySelector('${answer}[aria-busy="false"] h1')?.textContent.includes('长文本渲染测试手册')`);
  await until(`document.querySelector('${inline}[data-preview-ready="true"] iframe') && !document.querySelector('${answer} [data-conversation-pending]')`);
  await evaluate('document.fonts.ready.then(() => true)');
  const body = await inspect(md => md.closest('.local-agent__body').getBoundingClientRect().toJSON());
  const expand = inline + ' [data-ui-part="open-reader"]';
  const openLabel = await evaluate(`document.querySelector('${expand}').getAttribute('aria-label')`);
  assert.equal(openLabel, language === 'zh-CN' ? '在侧栏查看此版本' : 'View this version in the sidebar');
  await click('.conversation-navigation [data-navigation-index="1"]');
  await until(`document.querySelector('.local-agent__body').dataset.followingTail !== 'true'`);
  await until(`(() => {
    const ref = document.querySelector('${answer} a[data-footnote-ref]'), r = ref.getBoundingClientRect();
    return ref.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
  })()`);
  const article = await inspect(md => {
    const count = selector => md.querySelectorAll(selector).length;
    const html = [...md.querySelectorAll('.conversation-code')].filter(node => node.querySelector('header span').textContent === 'html');
    const escaped = [...md.querySelectorAll('p')].find(p => p.textContent.includes('不是斜体'));
    const inert = html.some(node => {
      const source = node.querySelector('pre code').textContent;
      return source.includes('<button type="button" data-test="example" onclick="this.textContent=\'changed\'">仅供阅读</button>') &&
        source.includes('<img src="not-requested.png" alt="源码中的图片">');
    }) && !md.querySelector('[data-test=example], img[src$="not-requested.png"], img[alt="源码中的图片"]');
    const text = md.textContent, pane = md.closest('.local-agent__body');
    return {
      width: pane.clientWidth, overflow: pane.scrollWidth - pane.clientWidth, characters: text.length,
      introduction: md.querySelector('h1 ~ p').innerText.includes('阅读进度 Reading progress'),
      chapters: [...md.querySelectorAll('h2')].map(h => parseInt(h.textContent)).filter(Number.isFinite),
      nested: ['li blockquote', 'li table', 'li .conversation-code', 'blockquote blockquote', 'li input:checked', 'li input:not(:checked)'].every(s => count(s)),
      escaped: !!escaped && !escaped.querySelector('em,strong,code,a'),
      unicode: ['العربية', 'עברית', '👩‍💻', '👍🏽'].every(sample => text.includes(sample)),
      html: html.filter(node => node.querySelector('pre code').textContent.includes('<')).length,
      inert, previews: count('iframe'), tables: count('table'), footnotes: count('li[data-footnote-anchor]'),
      math: count('.katex annotation'), display: count('.katex-display'), diagrams: count('.conversation-diagram img'),
      errors: [...md.querySelectorAll('.katex-error,[data-diagram-fallback]')].map(n => n.title || n.textContent),
    };
  });
  await record('long-text-start', { ...article, openLabel }, article.introduction && article.characters >= 40000 && article.overflow <= 1 && article.nested && article.unicode && article.escaped &&
    article.chapters.join() === '1,2,3,4,5,6,7,8,9,10,11,12,13,14' && article.html >= 2 && article.inert && article.previews === 1 &&
    article.tables >= 10 && article.footnotes >= 7 && article.math > article.display && article.display >= 5 &&
    article.diagrams === 6 && !article.errors.length);

  const citation = answer + ' a[data-footnote-ref]';
  const backlink = answer + ' li:target a[data-footnote-backref]';
  for (const action of ['click', 'enter']) {
    if (action === 'click') await click(citation);
    else await key('Enter');
    await until(`document.querySelector('${answer} li:target[data-footnote-anchor="user-content-fn-why-50k"]')?.textContent.includes('五万个非空白字符')`);
    await frame();
    const forward = await inspect(md => {
      const target = md.querySelector('li:target'), link = target.querySelector('a[data-footnote-backref]');
      const r = link.getBoundingClientRect();
      return { focused: target === document.activeElement, top: r.top,
        visible: link.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)) };
    });
    await record('long-text-definition-' + action, forward, forward.focused && forward.visible);
    if (action === 'click') await click(backlink);
    else {
      await evaluate(`document.querySelector('${backlink}').focus()`);
      await key('Enter');
    }
    // Native fragment navigation can set :target even if the next follow frame undoes the scroll.
    await frame();
    const back = await inspect(md => {
      const link = md.querySelector('a[data-footnote-ref]'), r = link.getBoundingClientRect();
      return { target: link.matches(':target'), focused: document.activeElement === link,
        visible: link.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)),
        top: r.top, following: md.closest('.local-agent__body').hasAttribute('data-following-tail') };
    });
    await record('long-text-footnote-' + action, back, back.target && back.focused && back.visible && !back.following);
  }
  await reveal('li .conversation-code');
  await until(`document.querySelector('${answer} li .conversation-code pre code span')`);
  const selected = await inspect(md => {
    const code = md.querySelector('li .conversation-code pre code'), selection = document.getSelection();
    selection.selectAllChildren(code);
    return { text: selection.toString(), source: code.textContent };
  });
  assert.match(selected.text, /const blocks = .+\nblocks\.forEach/);
  assert.equal(selected.source, selected.text + '\n');
  await click(answer + ' li .conversation-copy-button');
  assert.deepEqual(await evaluate('window.readerWorkbench.copies'), [selected.source]);
  await record('long-text-nested-code', { selected: selected.text, copied: selected.source }, true);

  await click(answer + ' a[href="https://spec.commonmark.org/"]');
  assert.deepEqual(await evaluate('window.readerWorkbench.external'), ['https://spec.commonmark.org/']);
  await reveal('[data-reading-image]');
  await until(`document.querySelector('${answer} [data-reading-image=ready] img')?.naturalWidth > 0`);
  await reveal('[data-reading-image]:not([data-reading-image=ready])');
  await until(`document.querySelector('${answer} [data-reading-image=error] [role=status]')`);
  const images = await inspect(md => ({
    loaded: md.querySelector('[data-reading-image=ready] img').alt,
    error: md.querySelector('[data-reading-image=error] [role=status]').textContent,
  }));
  await record('long-text-images', images, images.loaded === '渲染流程示意图' && images.error === '缺失的流程图 · Error: missing-flow.svg');
  await reveal('.conversation-math');
  await record('long-text-formulas', { rendered: article.math }, !article.errors.length);
  // Diagram images load lazily as the reader reaches them.
  await inspect(async md => {
    for (const image of md.querySelectorAll('.conversation-diagram img')) {
      image.scrollIntoView({ block: 'center' });
      await new Promise(requestAnimationFrame);
      await image.decode();
    }
  });
  await reveal('.conversation-diagram');
  await until(`[...document.querySelectorAll('${answer} .conversation-diagram img')].every(img => img.naturalWidth > 0)`);
  await record('long-text-diagrams', { rendered: article.diagrams }, article.diagrams === 6);

  await reveal('.interactive-preview--inline');
  const inside = (root, expression) => frameContent(root + ' iframe', expression);
  const checkScore = async (root, state) => {
    const scoreRow = await inside(root, `(${scoreLayouts})()`);
    const { layouts, text, score } = scoreRow;
    const { width, height, overflowY, scrollY, label, meter } = layouts[0];
    // Check the host clip as well as the sandbox's own viewport.
    const exposed = () => evaluate(`(() => {
      const iframe = document.querySelector('${root} iframe'), rect = iframe.getBoundingClientRect();
      const row = ${JSON.stringify(label)};
      const y = rect.top + (row.y + row.height - 1) * rect.height / ${height};
      return iframe.clientWidth === ${width} && iframe.clientHeight === ${height} &&
        [row.x + 1, row.x + row.width / 2, row.x + row.width - 1].every(x =>
          document.elementFromPoint(rect.left + x * rect.width / ${width}, y) === iframe);
    })()`);
    if (state !== 'default') {
      // Inspect the original position, before a wheel gesture can hide a covered score.
      const jump = await inspect(md => {
        const button = document.querySelector('.local-agent__jump-latest');
        const box = button.getBoundingClientRect(), pane = md.closest('.local-agent__body').getBoundingClientRect();
        return { left: box.left, right: box.right, edge: pane.right, text: md.getBoundingClientRect().right,
          preview: md.querySelector('iframe').getBoundingClientRect().right,
          hit: button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2)) };
      });
      const scoreVisible = await exposed();
      await record('long-text-jump-' + state, { jump, scoreVisible },
        scoreVisible && jump.hit && jump.right <= jump.edge && jump.left >= Math.max(jump.text, jump.preview));
    }
    if (state === 'expanded') {
      // The transcript still scrolls independently of the preview.
      const before = await inspect(md => md.closest('.local-agent__body').scrollTop);
      await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', x: body.left + 12, y: body.top + 120,
        deltaX: 0, deltaY: Math.round(height / 3) });
      await until(`document.querySelector('.local-agent__body').scrollTop > ${before}`);
      await frame();
    }
    const visible = await exposed();
    await record('long-text-score-' + state, { ...scoreRow, exposed: visible },
      layouts.length === 1 && overflowY <= 1 && scrollY === 0 && label.visible && meter.visible && visible &&
      score === 86 && text.includes('评分') && text.includes('86 分'));
  };
  const disclosure = root => inside(root, `[document.querySelector('#checklist').open, document.querySelector('#states').open]`);
  const headings = root => inside(root, `['checklist','states'].map(id => document.querySelector('#' + id + ' summary').innerText)`);
  assert.deepEqual(await disclosure(inline), [false, true]);
  assert.equal(await evaluate(`document.querySelector('${inline} iframe').sandbox.value`), 'allow-scripts');
  await checkScore(inline, 'default');
  const summary = await inside(inline, `(() => {
    const r = document.querySelector('#checklist summary').getBoundingClientRect();
    return { x: (r.left + r.width / 2) / innerWidth, y: (r.top + r.height / 2) / innerHeight };
  })()`);
  const rect = await inspect(md => md.querySelector('iframe').getBoundingClientRect().toJSON());
  const point = { x: rect.left + rect.width * summary.x, y: rect.top + rect.height * summary.y };
  assert(await evaluate(`document.elementFromPoint(${point.x},${point.y}) === document.querySelector('${inline} iframe')`));
  const colors = root => inside(root, `(() => {
    const style = getComputedStyle(document.documentElement);
    return { text: style.color, surface: style.backgroundColor, overflow: document.documentElement.scrollWidth - innerWidth };
  })()`);
  const readable = state => state.text !== state.surface && state.surface !== 'rgba(0, 0, 0, 0)' && state.overflow <= 1;
  const light = await colors(inline);
  const caption = await inspect(md => md.querySelector('.interactive-preview--inline').previousElementSibling.innerText);
  const labels = await headings(inline);
  await record('long-text-collapsed', { ...light, caption, labels }, readable(light) && caption.includes('交互预览 Interactive preview') &&
    labels[0] === '渲染检查清单 · Checklist' && labels[1] === '状态对照 · States');
  for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
    await cmd('Input.dispatchMouseEvent', { type, ...point, button: 'left', clickCount: 1 });
  }
  await frame();
  await until(`document.querySelector('${inline} iframe').getBoundingClientRect().height > ${rect.height}`);
  assert.deepEqual(await disclosure(inline), [true, true]);
  await record('long-text-inline', { opened: true, reads: await evaluate('window.artifactOpening.reads') }, true);
  await checkScore(inline, 'expanded');
  await evaluate(`document.querySelector('${expand}').focus()`);
  await key('Enter');
  await until(`document.querySelector('${reader}[data-preview-ready=true] iframe')`);
  assert.deepEqual(await disclosure(reader), [false, true]);
  assert.deepEqual(await headings(reader), labels);
  assert.deepEqual(await disclosure(inline), [true, true]);
  assert.deepEqual(await evaluate('window.artifactOpening.reads'), Array(2).fill('artifact:long-text-preview'));
  assert.deepEqual(await evaluate('window.artifactOpening.fileReads'), []);
  await evaluate("document.documentElement.dataset.theme='dark'");
  await until(`document.querySelectorAll('${answer} .conversation-diagram img').length === 6`);
  await reveal('.interactive-preview--inline');
  const dark = await colors(inline), side = await colors(reader);
  await record('long-text-reader', { dark, side }, readable(dark) && readable(side) && dark.text !== light.text &&
    dark.surface !== light.surface && dark.surface === side.surface && dark.text === side.text);
  assert.deepEqual(await disclosure(inline), [true, true], 'changing theme preserves the opened inline checklist');
  assert.deepEqual(await disclosure(reader), [false, true], 'the Reader keeps its own state');
  await checkScore(reader, 'sidebar');
  const table = '.conversation-table-scroll:has(th:nth-child(9))';
  // The preview retains its reading anchor until the next reader gesture.
  const previous = await inspect(md => md.closest('.local-agent__body').scrollTop);
  await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', x: body.left + 12, y: body.top + 120, deltaX: 0, deltaY: -240 });
  await until(`document.querySelector('.local-agent__body').scrollTop < ${previous}`);
  await reveal(table);
  const box = await evaluate(`document.querySelector('${answer} ${table}').getBoundingClientRect().toJSON()`);
  await cmd('Input.dispatchMouseEvent', { type: 'mouseWheel', x: box.x + 50, y: box.y + 75, deltaX: 2000, deltaY: 0 });
  await until(`document.querySelector('${answer} ${table}').scrollLeft > 0`);
  const narrow = await inspect(md => {
    const pane = md.closest('.local-agent__body'), table = md.querySelector('.conversation-table-scroll:has(th:nth-child(9))');
    const cell = table.querySelector('tbody tr:last-child td:last-child'), last = cell.getBoundingClientRect();
    return { width: pane.clientWidth, overflow: pane.scrollWidth - pane.clientWidth,
      tableScroll: table.scrollLeft, lastColumn: last.right <= table.getBoundingClientRect().right + 1 &&
        cell.contains(document.elementFromPoint(last.right - 12, last.top + 10)) };
  });
  await record('long-text-narrow-table', narrow, narrow.width < article.width && narrow.overflow <= 1 && narrow.tableScroll > 0 && narrow.lastColumn);
  await click('[data-ui-action="reader.controls.toggle"]');
  await until(`!document.querySelector('${reader}') && document.querySelector('.local-agent__body').clientWidth === ${article.width}`);
  await click('.local-agent__jump-latest');
  await until(`document.querySelector('.local-agent__body[data-following-tail]')`);
  const end = await inspect(md => {
    const pane = md.closest('.local-agent__body'), last = md.querySelector('h3:last-of-type'), r = last.getBoundingClientRect();
    return { title: last.textContent, visible: last.contains(document.elementFromPoint(r.left + 10, r.top + 8)),
      conclusion: last.nextElementSibling.innerText.includes('回归记录 Regression notes'),
      marker: md.textContent.includes('— 全文完 —'), overflow: pane.scrollWidth - pane.clientWidth };
  });
  await record('long-text-end', end, end.visible && end.title.includes('14.5') && end.conclusion && end.marker && end.overflow <= 1);
}
