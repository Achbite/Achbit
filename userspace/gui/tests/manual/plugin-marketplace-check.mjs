export async function checkPluginMarketplace({ navigate, evaluate, cmd, until, click, frame, key, type, selectFixture, record }) {
  const root = 'https://github.com/example/achbit-market-fixture', commit = 'a'.repeat(40);
  const source = root + '/tree/' + commit, license = root + '/blob/' + commit + '/LICENSE';
  const download = root + '/releases/download/1.0.0/echo.zip';
  const revealFailure = async (scope, message) => {
    const alert = scope + ' [role=alert]';
    const field = 'document.querySelector(' + JSON.stringify(alert) + ')';
    await until(field + '?.textContent.includes(' + JSON.stringify(message) + ')');
    await until(field + '?.querySelector("details:not([open])") && !' + field + '.innerText.includes(' + JSON.stringify(message) + ')');
    await click(alert + ' summary');
    await until(field + '?.innerText.includes(' + JSON.stringify(message) + ')');
  };
  const waitForAction = (selector, label) => until(`(() => {
    const button = document.querySelector(${JSON.stringify(selector)});
    return button?.textContent === ${JSON.stringify(label)} && !button.disabled;
  })()`);
  for (const [lang, width, viewport, all, enabled, installed, discover] of [
    ['zh-CN', 900, 1040, '全部', '已启用', '已安装', '插件市场'], ['en-US', 380, 412, 'All', 'Enabled', 'Installed', 'Marketplace'],
  ]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width: viewport, height: 900, deviceScaleFactor: 1, mobile: false });
    await navigate('settings-layout');
    await selectFixture('Language', lang);
    await selectFixture('Panel width', String(width));
    await selectFixture('Page', 'plugins');
    const nav = '.plugin-manager__nav button', active = nav + '[aria-pressed="true"]';
    const allButton = nav + ':nth-of-type(1)', enabledButton = nav + ':nth-of-type(2)', marketButton = '#setting-plugin-marketplace';
    const market = `section[aria-label="${discover}"]`, target = JSON.stringify(market);
    const current = () => evaluate(`document.querySelector('${active}')?.textContent.trim().replace(/ [0-9]+$/, '')`);
    const matches = () => evaluate(`Array.from(document.querySelector(${target}).querySelectorAll('article h3'), item => item.innerText)`);
    const inventoryRows = () => evaluate("[...document.querySelectorAll('.plugin-manager__summary strong')].map(e=>e.textContent)");
    const tabNames = () => evaluate(`[...document.querySelectorAll('${nav}')].map(button=>button.textContent.trim())`);
    await until("document.querySelectorAll('.plugin-manager__summary').length === 2");
    const labels = await tabNames(), allRows = await inventoryRows();
    const defaultAll = await current() === all && await evaluate('window.marketplaceFixture.requests === 0');
    const showsAdd = () => evaluate("!!document.querySelector('.plugin-manager__add')?.getClientRects().length");
    const allAdd = await showsAdd();
    await record(`plugin-inventory-all-${lang}-${width}`, {labels, allRows, defaultAll, allAdd},
      defaultAll && allAdd && labels.join('|') === [all + ' 2', enabled + ' 1', discover].join('|') && allRows.includes('Layout preview plugin'));
    await click(enabledButton);
    const enabledRows = await inventoryRows();
    await record(`plugin-inventory-enabled-${lang}-${width}`, {enabledRows}, await current() === enabled
      && await showsAdd() && enabledRows.length === 1 && allRows.includes(enabledRows[0]) && !enabledRows.includes('Layout preview plugin'));
    await click(marketButton);
    await until(`document.querySelector(${target})?.querySelector('[role=alert]')?.textContent.includes('503')`);
    await revealFailure(market, '503');
    const failedOnce = await evaluate('window.marketplaceFixture.requests === 1');
    await click(market + ' [role="alert"] + button');
    await until(`document.querySelector(${target})?.querySelectorAll('details').length === 2`);
    const retried = await evaluate('window.marketplaceFixture.requests === 2');
    const summary = await evaluate(`(() => {
      const section = document.querySelector(${target}), first = section.querySelector('article');
      const text = first.innerText;
      const controls = [...section.querySelectorAll('a, button, input, summary')].filter(e => e.getClientRects().length);
      const fits = controls.every(e => {const r=e.getBoundingClientRect(), p=section.getBoundingClientRect(); return r.left>=p.left-1 && r.right<=p.right+1;});
      return { text, fits, button: first.querySelector('button')?.textContent, paginated: !!section.querySelector('nav'), contribute:section.querySelector('.plugin-market__tools a').href };
    })()`);
    const installLabel = lang === 'zh-CN' ? '安装并启用' : 'Install & enable';
    const description = lang === 'zh-CN' ? '按原格式返回输入文本。' : 'Return supplied text in a consistent format.';
    await record('plugin-market-overview-' + lang + '-' + width, summary, summary.fits && !summary.paginated && summary.button === installLabel &&
      summary.text.includes(description) && summary.text.includes(lang === 'zh-CN' ? '技能' : 'Skill') && summary.text.includes('Anya') && summary.text.includes('1.0.0') && !summary.text.includes(commit) &&
      summary.contribute.endsWith(lang === 'zh-CN' ? '/CONTRIBUTING.zh-CN.md' : '/CONTRIBUTING.md'));
    await click(market + ' input[type="checkbox"]');
    const verified = await matches();
    await evaluate(`document.querySelector(${JSON.stringify(market + ' summary')}).focus()`);
    await key('Enter');
    const detail = async () => evaluate(`(() => {
      const page = document.querySelector(${target}), opened = page.querySelector('details[open]');
      const links = [...opened.querySelectorAll('a')].map(a => ({ text: a.innerText, href: a.href, title: a.title, accessibleName: a.getAttribute('aria-label') }));
      const panel = document.querySelector('.fixture-panel').getBoundingClientRect();
      const fits = [...opened.querySelectorAll('a, code')].every(e => {
        const r = e.getBoundingClientRect(); return r.width > 0 && r.left >= panel.left - 1 && r.right <= panel.right + 1;
      });
      return { links, text: opened.innerText, width: panel.width, fits };
    })()`);
    const echo = await detail();
    await click(market + ` a[href="${download}"]`);
    const urls = await evaluate('window.marketplaceFixture.externalUrls.slice()');
    const hasLink = (entry, href, text) => entry.links.some(item => item.href === href && item.text === text);
    const hasSource = entry => entry.links.some(item => item.href === source && item.text === commit.slice(0, 12) &&
      item.title?.includes(commit) && item.accessibleName?.includes(commit));
    const echoOkay = defaultAll && !await showsAdd() && failedOnce && retried && verified.length === 1 && verified[0] === 'Echo Tools'
      && hasSource(echo) && hasLink(echo, license, 'MIT') && echo.fits && echo.width === width && echo.text.includes('macos-arm64')
      && echo.text.includes(lang === 'zh-CN' ? '开源' : 'Open source')
      && urls.length === 1 && urls[0] === download && await current() === discover;
    await record(`plugin-market-verified-${lang}-${width}`, { defaultAll, failedOnce, retried, verified, echo, urls }, echoOkay);

    await click(market + ' input[type="checkbox"]');
    await type(market + ' input[type="search"]', 'Lee');
    const filtered = await matches();
    await click(market + ' summary');
    const theme = await detail();
    const kind = lang === 'zh-CN' ? '源码可查' : 'Source available';
    const themeOkay = filtered.length === 1 && filtered[0] === 'Quiet Theme' && hasLink(theme, license, 'Fixture Community License')
      && theme.text.includes(kind) && hasSource(theme) && theme.fits;
    await record(`plugin-market-author-${lang}-${width}`, { filtered, theme }, themeOkay);
    await click(allButton);
    await frame();
    const returned = await current() === all && await evaluate(`!document.querySelector(${target})`);
    const writes = await evaluate('window.marketplaceFixture.installations.slice()');
    await record(`plugin-market-return-${lang}-${width}`, { returned, writes }, returned && writes.length === 0);
    await click(marketButton);
    await type(market + ' input[type="search"]', 'Echo');
    const echoRow = market + ' article[aria-label="Echo Tools"]';
    const echoBtn = echoRow + ' button';
    const attempt = async () => {
      await waitForAction(echoBtn, installLabel);
      await evaluate(`(() => {window.marketplaceFixture.holdNext=true;const b=document.querySelector(${JSON.stringify(echoBtn)});b.click();b.click();})()`);
      await until('!!window.marketplaceFixture.finish');
    };
    await attempt();
    const queued = await evaluate(`({busy:document.querySelector(${JSON.stringify(echoBtn)}).disabled,writes:window.marketplaceFixture.commands.slice()})`);
    await click(enabledButton); await click(marketButton);
    await until(`document.querySelector(${JSON.stringify(echoBtn)})?.getAttribute('aria-busy')==='true'`);
    const persisted = await evaluate('window.marketplaceFixture.commands.length===1');
    let retriedInstall = false;
    if (lang === 'en-US') {
      await evaluate("window.marketplaceFixture.finish('reject')");
      await revealFailure(echoRow, 'Archive checksum mismatch');
      await attempt();
      retriedInstall = await evaluate('window.marketplaceFixture.commands.length===2');
    }
    await evaluate("window.marketplaceFixture.finish('" + (lang === 'en-US' ? 'activation-failed' : 'success') + "')");
    const manage = lang === 'zh-CN' ? '管理' : 'Manage';
    await waitForAction(echoBtn, manage);
    const success = await evaluate(`document.querySelector(${JSON.stringify(echoRow + ' [role="status"]')})?.innerText || ''`);
    if (lang === 'en-US') await revealFailure(echoRow, 'Fixture startup failed');
    const error = await evaluate(`document.querySelector(${JSON.stringify(echoRow + ' [role="alert"]')})?.innerText || ''`);
    await click(echoBtn);
    await until("[...document.querySelectorAll('.plugin-manager__summary[aria-expanded=true]')].some(b=>b.textContent.includes('Echo Tools'))");
    const managed = await current() === all;
    const first = queued.writes[0]?.marketplace;
    await record('plugin-market-install-' + lang + '-' + width, { queued, persisted, retriedInstall, error, success, managed },
      queued.busy && queued.writes.length === 1 && first?.id === 'echo' && first.version === '1.0.0' && first.kind === 'guidance' && first.manifestId === 'Echo Demonstration' && first.sha256 === 'b'.repeat(64)
      && managed && persisted && (lang === 'en-US' ? retriedInstall && error.includes('Fixture startup failed') && !success : error === '' && success === installed));
    await click(marketButton);
    const sourcePicker = lang === 'zh-CN' ? '市场来源' : 'Directory';
    const reviewed = await evaluate("document.querySelector('.plugin-market__source span')?.innerText");
    const writesBefore = await evaluate('window.marketplaceFixture.installations.length');
    await selectFixture(sourcePicker, 'github');
    const lazy = await evaluate('window.marketplaceFixture.externalReads.length === 0');
    await type('.plugin-market form input', 'example/plugins');
    await click('.plugin-market form button');
    await until("document.querySelectorAll('.plugin-market article').length === 2");
    const external = await evaluate(`[...document.querySelectorAll('.plugin-market article')].map(row=>({
      text:row.innerText,actions:[...row.querySelectorAll('button')].map(b=>b.innerText),
      source:row.querySelector('a')?.href,fits:row.scrollWidth<=row.clientWidth+1
    }))`);
    const unreviewed = await evaluate("document.querySelector('.plugin-market__source span')?.innerText");
    const cn = lang === 'zh-CN';
    const inspectLabel = cn ? '下载并检查' : 'Download & inspect';
    await record('external-market-github-' + lang, { lazy, external, reviewed, unreviewed }, lazy && external[0].text.includes(description) &&
      reviewed === (cn ? '经 Achbit 开发者审查' : 'Reviewed by Achbit developers') &&
      unreviewed === (cn ? '未经 Achbit 开发者审查' : 'Not reviewed by Achbit developers') &&
      external[0].text.includes('example/achbit-market-fixture/plugins/echo') &&
      external[0].actions.length === 2 && external[0].actions[1] === inspectLabel && external[1].actions.length === 1 &&
      external.every(item => item.fits && item.source.endsWith('/example/plugins/blob/HEAD/plugins.json') &&
        item.actions[0] === (cn ? 'AI 适配…' : 'Adapt with AI…')));
    const inspect = '.plugin-market__action button:last-child';
    const assessment = '.plugin-market__assessment';
    const assessed = () => evaluate(`(() => {
      const box=document.querySelector('${assessment}');
      return {text:box.innerText, buttons:[...box.querySelectorAll('button')].map(b=>b.innerText),fits:box.scrollWidth<=box.clientWidth+1,
        plugin:box.closest('article')?.getAttribute('aria-label'), count:document.querySelectorAll('${assessment}').length,
        writes:window.marketplaceFixture.installations.length};
    })()`);
    await click(inspect);
    await until("document.querySelector('.plugin-market__assessment')");
    const checked = await assessed();
    await record('external-market-skill-' + lang, checked, checked.plugin==='Echo Tools' && checked.count===1 && checked.fits &&
      checked.writes===writesBefore && checked.text.includes(commit) && checked.text.includes('SKILL.md') &&
      checked.text.includes(cn ? '可尝试复用单文件 Skill' : 'Single-file Skill candidate') && checked.text.includes(cn ? '请保留作者、来源和许可证' : 'Keep the author, source and license') &&
      checked.buttons.length===3);
    await click(assessment + ' button:nth-child(2)');
    await until("window.marketplaceFixture.nativeExports.length===1");
    const [nativeFile] = await evaluate('window.marketplaceFixture.nativeExports');
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=true');
    await click(assessment + ' button:nth-child(2)');
    await until("window.marketplaceFixture.downloaded.length===1");
    const [skill] = await evaluate('window.marketplaceFixture.downloaded');
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=false');
    await record('native-plugin-export-' + lang, nativeFile, nativeFile.filename==='SKILL.md' && nativeFile.text===skill.text);
    await record('external-market-export-' + lang, skill, skill.filename==='SKILL.md' &&
      skill.text==='---\nname: echo\ndescription: Echo a request.\n---\n\nRepeat the request verbatim.\n');
    await selectFixture(sourcePicker, 'dsh');
    await until("document.querySelector('.plugin-market article h3')?.innerText==='example/sample-dsh'");
    await click('.plugin-market article button');
    await until("document.querySelector('.plugin-market__draft textarea')");
    await key('Escape');
    const canceled = await evaluate("!document.querySelector('.plugin-market__draft') && !window.marketplaceFixture.adaptations.length && !window.marketplaceFixture.guards().length");
    await click('.plugin-market article[aria-label="example/slow-dsh"] ' + inspect);
    await until("document.querySelector('.plugin-market article button[aria-busy=true]')");
    await selectFixture(sourcePicker, 'pi');
    await until("document.querySelector('.plugin-market article h3')?.innerText.includes('@example/long-pi')");
    await click('.plugin-market article button');
    await until("document.querySelector('.plugin-market__draft textarea')");
    const draft = await evaluate(`(() => {
      const dialog=document.querySelector('.plugin-market__draft');
      return {text:dialog.querySelector('textarea').value, fits:dialog.scrollWidth<=dialog.clientWidth+1, focus:document.activeElement.tagName};
    })()`);
    const aborted = await evaluate("window.marketplaceFixture.abortedInspection && !document.querySelector('.plugin-market__assessment')");
    await record('external-market-draft-' + lang, {canceled,draft,aborted}, canceled && aborted && draft.fits && draft.focus==='TEXTAREA' &&
      draft.text.includes('https://www.npmjs.com/package/@example/long-pi-package-for-reading/v/1.4.0') && !draft.text.includes('Untrusted catalog text.'));
    await type('.plugin-market__draft textarea', 'Edited request for review');
    const refresh = await evaluate('window.marketplaceFixture.refresh()');
    await record('external-market-reload-' + lang, refresh, refresh.status==='needsUser' && refresh.guards.length===1 &&
      !refresh.guards[0].busy && refresh.guards[0].label.includes('@example/long-pi'));
    const send = '.plugin-market__draft .settings-actions button:last-child';
    await click(send);
    await revealFailure('.plugin-market__draft', 'Lost acknowledgement');
    const retained = await evaluate(`window.marketplaceFixture.guardedWhileSending && window.marketplaceFixture.refresh().status === 'needsUser' &&
      !window.marketplaceFixture.guards()[0].busy && document.querySelector('.plugin-market__draft textarea').value==='Edited request for review'`);
    await click(send);
    await until("!document.querySelector('.plugin-market__draft')");
    const sent = await evaluate(`({requests:window.marketplaceFixture.adaptations, writes:window.marketplaceFixture.installations.length,
      opened:window.marketplaceFixture.canOpenChat && !window.marketplaceFixture.guards().length,
      fits:document.querySelector('.plugin-market').scrollWidth<=document.querySelector('.plugin-market').clientWidth+1})`);
    await record('external-market-retry-' + lang, sent, retained && sent.opened && sent.fits && sent.writes===writesBefore && sent.requests.length===2 &&
      sent.requests[0].pluginId==='@example/long-pi-package-for-reading' && sent.requests[0].message==='Edited request for review' &&
      sent.requests[0].requestId===sent.requests[1].requestId && !sent.requests[0].snapshot);
    await selectFixture(sourcePicker, 'dsh');
    await until("document.querySelector('.plugin-market article h3')?.innerText==='example/sample-dsh'");
    await click(inspect);
    await revealFailure('.plugin-market article', '503');
    await click(inspect);
    await until("document.querySelector('.plugin-market__assessment')");
    const runtime = await assessed();
    await record('external-market-rewrite-' + lang, runtime, runtime.count===1 && runtime.plugin==='example/sample-dsh' &&
      runtime.fits && runtime.text.includes('1'.repeat(40)) && runtime.text.includes('dsh.bundle.patch') &&
      runtime.text.includes(cn ? '仅下载了部分源码' : 'Partial download') &&
      runtime.text.includes(cn ? '需要重写运行时逻辑' : 'Runtime code needs rewriting') && runtime.buttons.length===2);
    await click(assessment + ' button:first-child');
    await until("window.marketplaceFixture.nativeExports.length===2");
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=true');
    await click(assessment + ' button:first-child');
    await until("window.marketplaceFixture.downloaded.length===2");
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=false');
    await until("JSON.stringify(window.marketplaceFixture.nativeExports)===JSON.stringify(window.marketplaceFixture.downloaded)");
    await click(assessment + ' button:last-child');
    await until("document.querySelector('.plugin-market__draft textarea')");
    const review = await evaluate(`({label:document.querySelector('.plugin-market__draft label').innerText,
      draft:document.querySelector('.plugin-market__draft textarea').value, sent:window.marketplaceFixture.adaptations.length})`);
    await record('external-market-attachment-' + lang, review, review.sent===2 &&
      review.label.includes(cn ? '模型服务商' : 'model provider') && review.label.includes(cn ? '当前默认模型' : 'current default model') &&
      review.draft.includes('example/sample-dsh') && !review.draft.includes('cordis.patch.yml'));
    await click(send);
    await until("!document.querySelector('.plugin-market__draft')");
    const handoff = await evaluate(`(() => {
      const {downloaded,adaptations,installations,canOpenChat} = window.marketplaceFixture;
      const {pluginId,snapshot,message} = adaptations.at(-1);
      return {pluginId, same:snapshot===downloaded[1].text, source:snapshot?.includes('cordis.patch.yml'), filename:downloaded[1].filename,
        submitted:adaptations.length, message, writes:installations.length,canOpenChat};
    })()`);
    await record('external-market-handoff-' + lang, handoff, handoff.submitted===3 && handoff.pluginId==='example/sample-dsh' &&
      handoff.same && handoff.source && handoff.filename==='achbit-plugin-source.txt' && handoff.canOpenChat &&
      handoff.message===review.draft && handoff.writes===writesBefore);
    const combo = '.plugin-market article[aria-label="example/mixed-dsh"] ';
    await click(combo + inspect);
    await until("document.querySelector('.plugin-market__assessment select')");
    await selectFixture(cn ? '选择要导出的 Skill' : 'Choose a Skill to export', 'skills/beta/SKILL.md');
    await click(combo + assessment + ' button:nth-child(2)');
    await until("window.marketplaceFixture.nativeExports.length===3");
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=true');
    await click(combo + assessment + ' button:nth-child(2)');
    await until("window.marketplaceFixture.downloaded.length===3");
    await evaluate('window.__ACHBIT_BROWSER_PREVIEW__=false');
    await until("JSON.stringify(window.marketplaceFixture.nativeExports)===JSON.stringify(window.marketplaceFixture.downloaded)");
    const exported = await evaluate(`({
      text:document.querySelector('${combo}${assessment}').innerText,
      source:window.marketplaceFixture.downloaded[2], writes:window.marketplaceFixture.installations.length,
      fits:document.querySelector('.plugin-market').scrollWidth<=document.querySelector('.plugin-market').clientWidth+1
    })`);
    await record('external-market-mixed-' + lang, exported, exported.fits && exported.text.includes(cn ? '需要适配' : 'Adaptation required') &&
      exported.source.filename==='SKILL.md' && exported.source.text===skill.text.replace('name: echo', 'name: beta') && exported.writes===writesBefore);
  }
  await navigate('settings-layout', {largeMarket:'1'});
  await selectFixture('Language','en-US');
  await selectFixture('Page','plugins');
  await click('#setting-plugin-marketplace');
  await revealFailure('.plugin-market', '503');
  await click('.plugin-market [role="alert"] + button');
  const titles = () => evaluate("[...document.querySelectorAll('.plugin-market article h3')].map(e => e.innerText)");
  await until("document.querySelector('.plugin-market nav button:last-child')");
  const first = await titles();
  await click('.plugin-market nav button:last-child');
  const second = await titles();
  const filter = async label => {
    await evaluate(`[...document.querySelectorAll('.plugin-market__categories button')].find(b=>b.textContent === ${JSON.stringify(label)}).click()`);
    await frame();
  };
  await filter('Services');
  const service = await titles(), servicePage = await evaluate("!!document.querySelector('.plugin-market nav')");
  const fallback = await evaluate("document.querySelector('.plugin-market article a[href*=zip]')?.textContent");
  await click('.plugin-market article a[href*=zip]');
  const fallbackDownload = await evaluate("({urls:window.marketplaceFixture.externalUrls, writes:window.marketplaceFixture.installations})");
  await filter('All');
  const reset = await titles();
  await click('.plugin-market nav button:last-child');
  await type('.plugin-market input[type=search]', 'Text');
  const searched = await titles();
  await type('.plugin-market input[type=search]', 'palette');
  await waitForAction('.plugin-market article button', 'Manage');
  await click('.plugin-market article button');
  await until("document.querySelector('.plugin-manager__summary[aria-expanded=true]')?.textContent.includes('Layout preview plugin')");
  await record('plugin-market-categories-pagination', {first,second,service,servicePage,fallback,fallbackDownload,reset,searched,managed:true},
    first.length > 0 && second.length > 0 && first.length + second.length === 15 && !first.some(name=>second.includes(name)) && service.length === 1 && !servicePage &&
    fallback === 'Download' && fallbackDownload.urls.length === 1 && fallbackDownload.urls[0].endsWith('/extra-0.zip') && fallbackDownload.writes.length === 0 && first.join() === reset.join() && searched.join() === 'Echo Tools');
  await click('#setting-plugin-marketplace');
  await type('.plugin-market input[type=search]', 'Echo');
  const echoButton = '.plugin-market article[aria-label="Echo Tools"] button';
  await waitForAction(echoButton, 'Install & enable');
  const requests = await evaluate('window.marketplaceFixture.requests');
  await evaluate('window.marketplaceFixture.installElsewhere()');
  await click(echoButton);
  await waitForAction(echoButton, 'Manage');
  await revealFailure('.plugin-market article', 'Plugin already registered');
  const conflict = await evaluate("({error:document.querySelector('.plugin-market article [role=alert]')?.innerText,commands:window.marketplaceFixture.commands.length,requests:window.marketplaceFixture.requests})");
  await record('plugin-market-concurrent-install', conflict, conflict.error?.includes('Plugin already registered') && conflict.commands === 1 && conflict.requests === requests);
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
  await navigate('settings-layout', {fullSettings:'1'});
  await evaluate("[...document.querySelectorAll('.settings-nav button')].find(button=>button.textContent.trim()==='插件').click()");
  await until("document.querySelectorAll('.plugin-manager__summary').length===2");
  await click('.plugin-manager__nav button:nth-of-type(2)');
  await type('.plugin-manager__tools input', 'GitHub');
  const selectResult = async title => {
    await type('.settings-search input', title);
    const result = `[...document.querySelectorAll('.settings-search-result')].find(button=>button.querySelector('strong')?.innerText===${JSON.stringify(title)})`;
    await until(result);
    await evaluate(result + '.click()');
    await frame();
  };
  await selectResult('Layout preview plugin');
  const revealed = await evaluate(`({
    title:document.activeElement?.querySelector('strong')?.innerText,
    view:document.querySelector('.plugin-manager__nav [aria-pressed=true]')?.textContent.trim(),
    query:document.querySelector('.plugin-manager__tools input')?.value
  })`);
  await selectResult('插件市场');
  const marketFocused = await evaluate("document.activeElement?.id==='setting-plugin-marketplace' && document.activeElement.getAttribute('aria-pressed')==='true'");
  await record('plugin-inventory-search-navigation', {revealed, marketFocused},
    revealed.title === 'Layout preview plugin' && revealed.view === '全部 2' && revealed.query === '' && marketFocused);

  await cmd('Emulation.setDeviceMetricsOverride', { width: 412, height: 900, deviceScaleFactor: 1, mobile: false });
  await navigate('settings-layout', { taggedMarket: '1', largeMarket: '1' });
  await selectFixture('Language', 'en-US');
  await selectFixture('Panel width', '380');
  await selectFixture('Page', 'plugins');
  await click('#setting-plugin-marketplace');
  const reading = '.plugin-market__tags button[aria-label="Reading"]';
  await until("document.querySelector('.plugin-native__releases select')");
  await click('.plugin-market nav button:last-child');
  await click(reading);
  const mixed = await titles();
  await evaluate("document.querySelector('.plugin-market__tags button[aria-label=Documents]').focus()");
  await key('Enter');
  const selected = await evaluate(`({
    titles: [...document.querySelectorAll('.plugin-market article h3')].map(e => e.textContent),
    tags: document.querySelectorAll('.plugin-market__tags [aria-pressed=true]').length,
    caption: document.querySelector('.plugin-native .plugin-market__meta')?.innerText,
    fits: [...document.querySelectorAll('.plugin-market button, .plugin-market select')].every(e => {
      const r = e.getBoundingClientRect(), p = document.querySelector('.fixture-panel').getBoundingClientRect();
      return r.left >= p.left - 1 && r.right <= p.right + 1;
    })
  })`);
  await record('market-tag-intersection', { mixed, selected }, mixed.length === 2 && mixed.includes('Echo Tools')
    && selected.tags === 2 && selected.titles.length === 1 && selected.fits && selected.caption === 'Achbit · v1.1.0');
  await type('.plugin-market input[type=search]', 'not-present');
  const empty = await titles();
  await click('.plugin-market__filters > button');
  const cleared = await evaluate(`({ search: document.activeElement?.type, tags: document.querySelectorAll('.plugin-market__tags [aria-pressed=true]').length,
    reads: marketplaceFixture.catalogReads, publicReads: marketplaceFixture.requests })`);
  await record('market-clear-and-focus', cleared, !empty.length && !cleared.tags && cleared.search === 'search'
    && cleared.reads === 1 && !cleared.publicReads && (await titles()).length === 12);
  await evaluate(`(() => {
    const e = document.querySelector('.plugin-native__releases select');
    e.value = '1.0.0'; e.dispatchEvent(new Event('change', { bubbles:true }));
    marketplaceFixture.withdraw = true;
  })()`);
  await frame();
  const hideAndRestore = async () => {
    await type('.plugin-market input[type=search]', 'not-present');
    await until('!document.querySelector(".plugin-market .plugin-native")');
    await click('.plugin-market__filters > button');
    return evaluate(`({ version: document.querySelector('.plugin-native__releases select')?.value,
      disabled: document.querySelector('.plugin-native__releases button')?.disabled })`);
  };
  const restored = await hideAndRestore();
  await record('market-restore-selection', restored, restored.version === '1.0.0' && !restored.disabled);
  const reload = '.plugin-market__tools button[aria-label="Refresh list"]';
  await click(reload);
  await until('marketplaceFixture.catalogReads === 2');
  const changed = await evaluate(`({ version: document.querySelector('.plugin-native__releases select')?.value,
    disabled: document.querySelector('.plugin-native__releases button')?.disabled })`);
  await record('market-version-withdrawn', changed, changed.version === '' && changed.disabled);
  const unavailable = await hideAndRestore();
  await record('market-restore-withdrawal', unavailable, unavailable.version === '' && unavailable.disabled);
  await evaluate('marketplaceFixture.catalogFailed = true');
  await click(reload);
  await until("document.querySelector('.plugin-market [role=alert]')?.textContent.includes('Invalid signature')");
  await revealFailure('.plugin-market', 'Invalid signature');
  const failure = await evaluate(`({ publicReads: marketplaceFixture.requests, writes: marketplaceFixture.commands.length,
    articles: document.querySelectorAll('.plugin-market article').length })`);
  await record('market-signature-stop', failure, !failure.publicReads && !failure.writes && !failure.articles);

  await evaluate("marketplaceFixture.catalogFailed = false; marketplaceFixture.currentTarget = 'next-host-324'");
  await click('.plugin-market [role="alert"] + button');
  await until("document.querySelector('.plugin-market [role=alert]')?.textContent.includes('connected Host changed')");
  const reads = await evaluate('marketplaceFixture.statusReads');
  await click('.plugin-market [role="alert"] + button');
  await until("marketplaceFixture.catalogReads === 5");
  await frame();
  const retry = await evaluate(`({ status:marketplaceFixture.statusReads, ready:document.querySelector('.plugin-native__releases button:enabled')?.textContent === 'Install',
    version:document.querySelector('.plugin-native .plugin-market__meta')?.textContent,
    buttons:document.querySelectorAll('.plugin-native button').length,
    selects:document.querySelectorAll('.plugin-native select').length,
    alert:document.querySelector('.plugin-market [role=alert]')?.textContent })`);
  await record('market-host-changed', retry, retry.status === reads + 1 && retry.ready && !retry.alert
    && retry.version === 'Achbit · v1.1.0' && retry.buttons === 1 && retry.selects === 0);
  await evaluate("marketplaceFixture.withdraw = false");
  await click(reload);
  await until("marketplaceFixture.catalogReads === 6");
  await frame();
  const more = await evaluate(`({ ready:!!document.querySelector('.plugin-native__releases select'),
    version:document.querySelector('.plugin-native__releases select')?.value,
    choices:document.querySelectorAll('.plugin-native__releases option').length })`);
  await record('market-host-version-options', more, more.ready && more.version === '1.1.0' && more.choices === 2);

  await navigate('settings-layout', { taggedMarket: '1', slowLegacy: '1' });
  await selectFixture('Page', 'plugins');
  await click('#setting-plugin-marketplace');
  await until("typeof marketplaceFixture.releasePublic === 'function'");
  await frame();
  const early = await evaluate(`({ native:marketplaceFixture.nativeReads, requests:marketplaceFixture.requests,
    install:document.querySelector('.plugin-native__releases button')?.disabled,
    redundant:!!document.querySelector('.plugin-native select') || document.querySelectorAll('.plugin-native button').length!==1 })`);
  await evaluate('marketplaceFixture.releasePublic()');
  await until("document.querySelectorAll('.plugin-market article').length===3");
  await record('market-old-independent', early, early.native === 1 && early.requests === 1 && early.install === false && !early.redundant);
}
