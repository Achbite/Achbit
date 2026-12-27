import assert from 'node:assert/strict';

export function waitForNavigationLayout(evaluate) {
  // Desktop animates the grid. On narrow windows the drawer itself changes width.
  return evaluate(`Promise.all(Array.from(document.querySelectorAll('.achbit-gui-workbench, .achbit-gui-navigation-body'))
    .flatMap(el => el.getAnimations().map(animation => animation.finished))).then(() => true)`);
}

// Real workbench: session navigation yields the whole surface to settings and returns unchanged.
export async function checkNavigationRail({ navigate, cmd, evaluate, until, click, key, type, frame, record }) {
  const q = s => `document.querySelector(${JSON.stringify(s)})`;
  const toggle = '.achbit-gui-navigation-toggle', gear = '[data-ui-action="navigation.sidebar.settings"]';
  const back = '[data-ui-action="navigation.toolbar.back"]', forward = '[data-ui-action="navigation.toolbar.forward"]';
  const fresh = '[data-ui-action="navigation.sidebar.new-chat"][data-ui-target*=primary]';
  const project = '[data-ui-action="navigation.sidebar.toggle-project"]', independent = '[data-ui-action="navigation.sidebar.toggle-standalone"]';
  const other = '[data-ui-action="navigation.sidebar.open-session"][data-ui-target*=other]', input = '[data-ui-action="composer.controls.input"]';
  const settings = '.achbit-gui-settings-panel', read = '[data-ui-action="reader.controls.toggle"]';
  const at = async ({x,y}) => {
    for (const [event, extras] of [['mouseMoved',{}],['mousePressed',{button:'left',buttons:1,clickCount:1}],['mouseReleased',{button:'left',clickCount:1}]]) await cmd('Input.dispatchMouseEvent',{type:event,x,y,...extras});
    await frame();
  };
  const metrics = async (width,height=800) => { await cmd('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false}); await frame(); };
  const point = s => evaluate(`(()=>{const r=${q(s)}.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
  const anchors = async () => Promise.all([toggle, back, forward, gear+' svg', fresh+' svg'].map(point));
  const opened = () => evaluate(q(toggle)+`.getAttribute('aria-expanded')==='true'`);
  const hit = s => evaluate(`(()=>{const e=${q(s)},r=e.getBoundingClientRect();return !!r.width&&e.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))})()`);
  const settled = () => waitForNavigationLayout(evaluate);
  const checkCycle = async n => {
    await settled();
    const before = await anchors(), start = await opened();
    await evaluate(`void(window.railNode=${q(toggle)})`);
    for (let i=0;i<n;i++) {
      await at(before[0]); assert.equal(await opened(), i%2===0?!start:start);
      await settled();
      assert.equal(await evaluate(`window.railNode===${q(toggle)}&&window.gearNode===${q(gear)}`),true);
      assert.deepEqual(await anchors(),before);
    }
    return before;
  };
  await metrics(1420);
  await navigate('send-echo', {scene:'opening'});
  await until(q('.achbit-gui-conversation-opening[role="status"]'));
  await frame();
  assert.equal(await evaluate('window.echoFixture.readMarker()'), null, 'opening is not a visible reply');
  await evaluate("window.echoFixture.profilePhase('error')");
  await until(q('.achbit-gui-conversation-opening[role="alert"]'));
  assert.equal(await evaluate('window.echoFixture.readMarker()'), null, 'an opening error is not a visible reply');
  await evaluate("window.echoFixture.profilePhase('ready')");
  await until(q(input) + " && window.echoFixture.readMarker() === 'run:fixture:completed'");
  await click(gear); await until(q('.settings-nav-item'));
  await evaluate("window.echoFixture.finishRun('run:settings')"); await frame();
  assert.equal(await evaluate('window.echoFixture.readMarker()'), 'run:fixture:completed', 'settings cover the conversation');
  await key('Escape'); await until("window.echoFixture.readMarker() === 'run:settings:completed'");
  const expandReader = '[data-ui-action="reader.controls.toggle-expanded"]';
  await click(read); await until(q(expandReader));
  const floating = '.local-agent--expanded .local-agent__chat-surface--floating';
  await click(expandReader); await until(q(floating + ':not([inert]) .local-agent__chat-heading button'));
  await evaluate("window.echoFixture.finishRun('run:floating')");
  await until("window.echoFixture.readMarker() === 'run:floating:completed'");
  await click(floating + ' .local-agent__chat-heading button');
  await until(q(floating) + '.inert && getComputedStyle(' + q(floating + ' .local-agent__viewport') + ').visibility === "hidden"');
  await evaluate("window.echoFixture.finishRun('run:reader')"); await frame();
  assert.equal(await evaluate('window.echoFixture.readMarker()'), 'run:floating:completed', 'minimized chat hides the reply');
  const completedDot = '.achbit-gui-session-row--active .local-agent__run-label--completed circle';
  const dot = await evaluate(`(() => {
    const circle = ${q(completedDot)}, slot = circle.closest('[role=status]');
    const reference = document.createElement('span');
    reference.style.color = 'var(--ac-accent)';
    slot.append(reference);
    const accent = getComputedStyle(reference).color;
    reference.remove();
    return { fill: getComputedStyle(circle).fill, accent, diameter: circle.getBoundingClientRect().width, slot: slot.clientWidth };
  })()`);
  await record('sidebar-unread-completion', dot, dot.fill === dot.accent && Math.abs(dot.diameter - 8) < .25 && dot.slot === 16);
  await click('.local-agent__chat-launcher'); await until("window.echoFixture.readMarker() === 'run:reader:completed'");
  assert.equal(await evaluate(q(completedDot)), null);
  await click(expandReader); await until('!' + q(floating));
  await evaluate("window.echoFixture.finishRun('run:split')");
  await until("window.echoFixture.readMarker() === 'run:split:completed'");
  await click(read); await until('!' + q('.local-agent--reading'));

  await navigate('send-echo',{scene:'navigation'}); await until(q(input));
  await evaluate(`void(window.gearNode=${q(gear)})`);
  assert.equal(await evaluate(q(project)+`.getAttribute('aria-expanded')`),'true');
  const directory = '#achbit-navigation-content';
  const decorations = '.achbit-gui-sidebar-count,.achbit-gui-project-count,.achbit-gui-sidebar-footer small,.achbit-gui-session-row [data-ui-icon="session"],.achbit-gui-sidebar-workspace';
  assert.equal(await evaluate(q(decorations)),null);
  await click(project); assert.equal(await evaluate(q(project)+`.getAttribute('aria-expanded')`),'false'); assert.equal(await evaluate(q(decorations)),null); await click(project);
  assert.equal(await evaluate(q(independent)+'.textContent.trim()'),'对话');
  for (const selector of [
    '[data-ui-action="navigation.sidebar.project-create-menu"]',
    '.achbit-gui-project-archive-group__actions [data-ui-action="navigation.sidebar.new-chat"]',
    '[data-ui-action="navigation.sidebar.project-menu"]',
    '[data-ui-action="navigation.sidebar.new-chat"][data-ui-target*=standalone]',
    '[data-ui-action="navigation.sidebar.session-menu"]',
  ]) {
    assert.equal(await evaluate(q(selector) + ".matches('button[data-ui-component=IconButton][aria-label]')"), true, selector);
  }
  const groups = '[data-ui-action="navigation.sidebar.toggle-projects"]';
  const pointer = (x, y) => cmd('Input.dispatchMouseEvent', {type: 'mouseMoved', x, y});
  const readFold = selector => evaluate(`(() => {
    const button = ${q(selector)}, branch = document.getElementById(button.getAttribute('aria-controls'));
    const arrow = button.querySelector('.achbit-gui-sidebar-chevron');
    const folder = button.querySelector('.achbit-gui-project-folder');
    const range = document.createRange(); range.selectNodeContents(button.querySelector('.achbit-gui-project-name') ?? button.firstChild);
    return { visible: getComputedStyle(arrow).opacity, direction: arrow.dataset.uiIcon, folder: folder && getComputedStyle(folder).opacity,
      expanded: button.getAttribute('aria-expanded') === 'true', hidden: branch.hidden, textX: range.getBoundingClientRect().left };
  })()`);
  for (const selector of [groups, project, independent]) {
    await evaluate(q(selector) + '.scrollIntoView({block:"nearest"})');
    await pointer(600, 20); await frame();
    const resting = await readFold(selector);
    assert.equal(resting.visible, '0'); assert.equal(resting.hidden, !resting.expanded);
    if (selector === project) assert.equal(resting.folder, '1');
    const p = await point(selector); await pointer(p.x, p.y); await frame();
    const hovered = await readFold(selector);
    assert.equal(hovered.visible, '1'); assert.equal(hovered.textX, resting.textX);
    if (selector === project) assert.equal(hovered.folder, '0');
    await click(selector);
    const folded = await readFold(selector);
    assert.equal(folded.hidden, resting.expanded); assert.equal(folded.expanded, !resting.expanded);
    assert.equal(folded.direction, folded.expanded ? 'chevronDown' : 'chevronRight');
    await pointer(600, 20); await key('Tab'); await evaluate(q(selector) + '.focus()');
    const focused = await readFold(selector);
    assert.equal(focused.visible, '1'); assert.equal(focused.textX, resting.textX);
    await key('Enter'); assert.equal((await readFold(selector)).expanded, resting.expanded);
    await evaluate(q(selector) + '.blur()');
  }
  await evaluate(q(directory)+'.scrollTop=0'); await frame();
  const background = selector => evaluate(`getComputedStyle(${q(selector)}).backgroundColor`);
  const windowFill = await background('.achbit-gui-workbench');
  assert.equal(await background('.achbit-gui-navigation-body'), 'rgba(0, 0, 0, 0)');
  assert.equal(await background(fresh), 'rgba(0, 0, 0, 0)');
  assert.ok(await evaluate(`parseFloat(getComputedStyle(${q(fresh)}).borderRadius) > 0`));
  const mainFill = await background('.achbit-gui-session-main');
  const cards = '.achbit-gui-context-panel .achbit-gui-task-list-card';
  await until(q(cards + '.achbit-gui-output-card'));
  const frames = await evaluate(`Array.from(document.querySelectorAll(${JSON.stringify(cards)}), card => {
    const style = getComputedStyle(card);
    return { title: card.querySelector('h2').textContent, fill: style.backgroundColor,
      widths: [style.borderTopWidth, style.borderRightWidth, style.borderBottomWidth, style.borderLeftWidth],
      radii: [style.borderTopLeftRadius, style.borderTopRightRadius, style.borderBottomRightRadius, style.borderBottomLeftRadius] };
  })`);
  assert.deepEqual(frames.map(card => card.title), ['任务', '产出']);
  await record('workbench-context-cards', frames, await background('.achbit-gui-context-panel') === mainFill &&
    await background('.achbit-gui-session-main .local-agent') === mainFill &&
    frames.every(card => card.fill === mainFill && card.widths.every(width => width === '1px') &&
      card.radii.every(radius => parseFloat(radius) > 0)));
  // Keep the CSS viewport fixed while sampling edges at common desktop display scales.
  for (const deviceScaleFactor of [1, 1.25, 1.5, 2]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width:1420, height:800, deviceScaleFactor, mobile:false });
    await frame();
    const surface = await evaluate(`(() => {
      const composer = getComputedStyle(${q('.local-agent__composer--message')}, '::before');
      const cards = Array.from(document.querySelectorAll(${JSON.stringify(cards)}), element => getComputedStyle(element));
      const list = ${q(directory)}, grip = ${q('.achbit-gui-navigation-resize')};
      return { scale: devicePixelRatio, gutter: list.offsetWidth - list.clientWidth,
        clear: list.getBoundingClientRect().right <= grip.getBoundingClientRect().left + .5,
        edges: [composer, ...cards].map(s => [s.boxShadow, s.borderTopColor, s.borderTopWidth]) };
    })()`);
    assert.equal(surface.edges.length, 3);
    assert.notEqual(surface.edges[0][0], 'none');
    for (const edge of surface.edges.slice(1)) assert.deepEqual(edge, surface.edges[0]);
    await record('workbench-edges-' + deviceScaleFactor, surface,
      surface.scale === deviceScaleFactor && surface.clear && surface.gutter === 10 && await hit(toggle));
  }
  await metrics(1420);
  const heading = '.achbit-gui-titlebar .local-agent__heading';
  const modes = '.achbit-gui-sidebar-brand .project-collaboration-control [role="radiogroup"]';
  assert.equal(await evaluate(q(heading+' strong')+'.innerText.trim()'),'左侧导航与设置入口');
  assert.deepEqual(await evaluate(`Array.from(${q(modes)}.querySelectorAll('input'), e => e.value)`), ['standard','planner']);
  const radioFace = modes + ' [data-ui-component="RadioSegment"]:checked + span';
  const selectedSkin = await evaluate(`(() => {
    const face = ${q(radioFace)}, sample = document.createElement('i');
    sample.style.backgroundColor = 'var(--ac-selection)';
    face.parentElement.append(sample);
    const shared = getComputedStyle(sample).backgroundColor;
    sample.remove();
    return { fill: getComputedStyle(face).backgroundColor, shared, shadow: getComputedStyle(face).boxShadow };
  })()`);
  assert.equal(selectedSkin.fill, selectedSkin.shared);
  assert.equal(selectedSkin.shadow, 'none');
  assert.equal(await evaluate(q(heading)+`.querySelectorAll('svg,i,small').length`),0);
  assert.equal(await evaluate(`getComputedStyle(${q(heading+' strong')}).fontWeight`),'600');
  await click(independent); assert.equal(await evaluate(q(independent)+`.getAttribute('aria-expanded')`),'false'); await click(independent);
  await type(input, '保留这段导航草稿'); await evaluate(`void(window.draftNode=${q(input)})`);
  const pill = () => evaluate(`(()=>{const b=${q(gear)},g=b.querySelector('svg'),l=b.querySelector('span'),r=b.getBoundingClientRect(),i=g.getBoundingClientRect(),s=l.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height,glyph:i.width,font:parseFloat(getComputedStyle(l).fontSize),labelInButton:s.width>0&&s.left>=r.left&&s.right<=r.right,edgeHit:b.contains(document.elementFromPoint(r.right-4,r.y+r.height/2)),radius:parseFloat(getComputedStyle(b).borderTopLeftRadius),fill:getComputedStyle(b).backgroundColor}})()`);
  const expandedPill=await pill();
  assert.deepEqual([expandedPill.height, expandedPill.glyph, expandedPill.font, expandedPill.radius], [36, 17, 14, 9]);
  assert.ok(expandedPill.width>expandedPill.height && expandedPill.labelInButton && expandedPill.edgeHit);
  assert.equal(expandedPill.fill,'rgba(0, 0, 0, 0)', 'the full settings target has no inactive fill');
  const points=await checkCycle(4);
  await evaluate(q(directory)+'.scrollTop=180'); await frame(); assert.ok(await evaluate(q(directory)+'.scrollTop')>0);
  assert.deepEqual(await anchors(),points); await evaluate(q(directory)+'.scrollTop=0');
  await until(q(directory)+`.hasAttribute('data-fade-end')`); await evaluate(q(directory)+'.scrollTop='+q(directory)+'.scrollHeight');
  await until('!'+q(directory)+`.hasAttribute('data-fade-end')`); await evaluate(q(directory)+'.scrollTop=0'); await frame();
  const footerLine=await evaluate(`getComputedStyle(${q('.achbit-gui-sidebar-footer__row')}).borderTopWidth`);
  await record('navigation-expanded',{points,expandedPill,footerLine,decorations:await evaluate(`document.querySelectorAll(${JSON.stringify(decorations)}).length`),sameNode:true},footerLine==='0px'&&await hit(toggle)&&await hit(gear));
  // Keep settings reachable while the copy result is visible, including during a rail fold.
  const menu = '[data-ui-action="navigation.sidebar.session-menu"][data-ui-target*="session:echo"]';
  const notice = '.achbit-gui-workbench > .local-agent__ui-events .local-agent__ui-event';
  const update = '.achbit-gui-sidebar-footer .product-update-notice button';
  const checkCopyNotice = async (mode, target=gear) => {
    const gap = await evaluate(`${q(target)}.getBoundingClientRect().top - ${q(notice)}.getBoundingClientRect().bottom`);
    await record('navigation-copy-' + mode, {gap}, gap > 0 && await hit(target) && await hit(gear + ' svg') && await hit(notice + ' button'));
  };
  // Deliver native update events to the real footer. Scope both stubs to this interaction.
  await evaluate(`(() => {
    const clipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard'), tauri = window.__TAURI__;
    window.__TAURI__ = {
      core: {invoke:async () => ({phase:'idle'})},
      event: {listen:async (name,fn) => {
        if (name==='achbit:product-update') window.setPhase = phase => fn({payload:{phase}});
        return () => {};
      }}
    };
    const stop = window.echoFixture.installProductUpdateMonitor();
    Object.defineProperty(navigator,'clipboard',{configurable:true,value:{
      async writeText(id) { window.copiedSession = id; throw Error('denied'); }
    }});
    window.restoreCopyTest = () => {
      window.setPhase('idle'); stop(); window.__TAURI__ = tauri;
      if (clipboard) Object.defineProperty(navigator,'clipboard',clipboard); else delete navigator.clipboard;
      delete window.copiedSession; delete window.setPhase; delete window.restoreCopyTest;
    };
  })()`);
  try {
    await click(menu);
    await until(q('#achbit-session-menu'));
    const copy = await evaluate(`(() => {
      const el=[...document.querySelectorAll('#achbit-session-menu [role="menuitem"]')].find(item => item.textContent.includes('复制对话 ID'));
      const r=el.getBoundingClientRect(); return {x:r.x+r.width/2,y:r.y+r.height/2};
    })()`);
    await at(copy);
    await until(q(notice)+`?.textContent.includes('复制失败')`);
    assert.equal(await evaluate('window.copiedSession'), 'session:echo');
    await checkCopyNotice('expanded');
    await evaluate("window.setPhase('waiting')"); await until(q(update));
    await checkCopyNotice('waiting',update);
    await at(points[0]);
    await until(q('.achbit-gui-navigation-body') + '.clientWidth === 46');
    await evaluate("window.setPhase('error');window.echoFixture.navigationDensity('compact')");
    await until(q(update)+'.offsetHeight === 26');
    await checkCopyNotice('retry-compact',update);
  } finally {
    await evaluate("window.restoreCopyTest();window.echoFixture.navigationDensity('comfortable')");
    await frame();
  }
  await checkCopyNotice('collapsed');
  const foldedPill=await pill();
  assert.deepEqual([foldedPill.x,foldedPill.y,foldedPill.width,foldedPill.height],[expandedPill.x,expandedPill.y,expandedPill.height,expandedPill.height]);
  assert.ok(!foldedPill.labelInButton && foldedPill.edgeHit);
  await record('navigation-icon-rail',{width:await evaluate(q('.achbit-gui-navigation-body')+'.clientWidth'),points:await anchors()},await hit(fresh)&&await hit(gear)&&await evaluate(q(directory)+'.hidden'));
  assert.equal(await evaluate(q('.achbit-gui-navigation-body')+'.clientWidth'),46);
  await at(points[3]); await until(q('.settings-nav-item')); assert.equal(await evaluate(q(settings)+`.contains(${q('.settings-nav')})`),true);
  const close='.achbit-local-agent-settings__close', nav='.settings-navigation-slot';
  assert.equal(await background(nav + ' .settings-nav'), windowFill);
  assert.equal(await evaluate(q(close)+".getAttribute('aria-keyshortcuts')"), 'Escape');
  assert.equal(await evaluate(q(close+" kbd[aria-hidden=true]")+".innerText"), 'Esc');
  const fullSettings=()=>evaluate(`(()=>{const s=${q(settings)}.getBoundingClientRect(),w=${q('.achbit-gui-workbench')}.getBoundingClientRect(); return s.left===w.left&&s.right===w.right&&s.bottom===w.bottom&&!${q(toggle)}&&${q(nav)}.getBoundingClientRect().height>0&&${q(back)}&&${q(forward)}&&${q(gear)}.getClientRects().length===0&&${q('.achbit-gui-session-navigation')}.inert&&${q('.achbit-gui-shell')}.inert})()`);
  assert.ok(await fullSettings());
  await at(points[3]); assert.equal(await evaluate(`!!${q(settings)}`),true); await click(close); await until('!'+q(settings)); assert.equal(await opened(),false);
  await evaluate(q(gear)+'.focus()'); await key('Enter'); await until(q('.settings-nav-item')); await key('Escape'); await until('!'+q(settings));
  assert.equal(await evaluate(`document.activeElement===window.gearNode && ${q(toggle)}.getAttribute('aria-controls')==='achbit-navigation-content'`),true); await at(points[0]);
  await settled();
  await evaluate(q(other) + ".scrollIntoView({block:'nearest'})");
  assert.ok(await hit(other), 'The expanded rail must expose the session under the pointer');
  await click(other); await until(`window.echoFixture.selected()==='session:other' && !${q(back)}.disabled`);
  await click(back); await until(`window.echoFixture.selected()==='session:echo' && !${q(forward)}.disabled`);
  await click(forward); await until(`window.echoFixture.selected()==='session:other' && !${q(back)}.disabled`);
  await click(back); await until(`${q(input)}.value==='保留这段导航草稿'`);
  await evaluate(q(gear)+'.focus()'); await key('Enter'); await until(q('.settings-nav-group > button[data-page="agent"]'));
  await click('.settings-nav-group > button[data-page="agent"]');
  await until(q('#setting-page-agent .settings-field__edit-prompt'));
  await click('#setting-page-agent .settings-field__edit-prompt');
  const editor = '#setting-page-agent .settings-field--instructions textarea'; await until(q(editor));
  await type(editor, '仅在本页保留的测试编辑'); await click(close); await until(q('dialog[open]'));
  await key('Escape'); await until('!'+q('dialog[open]')); assert.equal(await evaluate(q(editor)+'.value'),'仅在本页保留的测试编辑');
  assert.equal(await evaluate('window.echoFixture.selected()'),'session:echo');
  await record('navigation-settings-cancel',{draft:await evaluate(q(editor)+'.value'),settingsInSheet:await evaluate(q(settings)+`.contains(${q('.settings-nav')})`),groups:await evaluate(`document.querySelectorAll('.settings-nav-item').length`)},await fullSettings()&&await hit(close));
  await click(back); await until(q('dialog[open]')); await click('dialog[open] button[data-variant=danger]'); await until('!'+q(settings));
  await evaluate(q(toggle)+'.focus()'); await key('Enter'); assert.equal(await opened(),false); assert.equal(await evaluate(`document.activeElement===${q(toggle)}`),true);
  await click(read); await until(q('.local-agent--reading')); const readerAnchors=await checkCycle(2);
  assert.equal(await evaluate(q(input)+'.value'),'保留这段导航草稿'); await click(read);
  await metrics(390,730); assert.equal(await opened(),false); await evaluate(q(toggle)+'.focus()'); await key('Enter');
  assert.equal(await evaluate(q('.achbit-gui-shell')+'.inert'),true); await key('Escape'); assert.equal(await opened(),false);
  await click(toggle); await click('.achbit-gui-navigation-backdrop'); assert.equal(await opened(),false);
  await click(toggle); await settled(); assert.notEqual(await background('.achbit-gui-navigation-body'), 'rgba(0, 0, 0, 0)');
  // The preceding copy warning can still cover the last row on a fast run.
  // Verify its normal expiry and the drawer's own hit target before selecting.
  await until('!'+q(notice));
  await evaluate(q(other) + ".scrollIntoView({block:'nearest'})");
  assert.ok(await hit(other), 'The drawer must expose the session under the pointer');
  await record('navigation-drawer',{readerAnchors,width:await evaluate(q('.achbit-gui-navigation-body')+'.clientWidth'),backgroundInert:await evaluate(q('.achbit-gui-shell')+'.inert')},await hit(gear)&&await hit(toggle));
  await click(other); await until(`window.echoFixture.selected()==='session:other'`); assert.equal(await opened(),false);
  await settled(); await click(gear); await until(q('.settings-nav-item')); assert.ok(await evaluate(q('.settings-body')+'.getBoundingClientRect().width')>275);
  assert.ok(await fullSettings()); await click(close); await until('!'+q(settings)); await settled(); await click(fresh); await until('window.echoFixture.selected()===null');
  assert.equal(await evaluate(`document.documentElement.scrollWidth <= innerWidth`),true);
  await metrics(1420); assert.equal(await opened(),false); // a drawer never changes the desktop choice
  await click(toggle);
  const projectChat = '.achbit-gui-project-archive-group__compose';
  const namedChat = '[data-ui-action="navigation.sidebar.open-session"][data-ui-target*="session:echo"]';
  const title = heading + ' strong';
  assert.equal(await evaluate(q(title)), null);
  assert.ok(await hit(modes));
  const row = await point(project); await pointer(row.x, row.y); await frame();
  await click(projectChat); await until(q(modes));
  assert.equal(await evaluate(q(title)), null);
  await click(namedChat); await until(q(title) + '?.textContent === "左侧导航与设置入口"');
  await navigate('send-echo', {scene: 'new'}); await until(q(input));
  await type(input, '尚未发送的草稿');
  await record('new-chat-empty-heading', { title: await evaluate(q(title)), draft: await evaluate(q(input) + '.value') },
    await evaluate(q(title) + ' === null') && await hit(fresh) && await evaluate(q(input) + '.value') === '尚未发送的草稿');

  await checkSidebarMode({ navigate, cmd, evaluate, until, click, frame, record });
  await metrics(1200,900);
}

// These measurements run in the browser against the composed workbench.
function sidebarModeLayout() {
  const find = selector => document.querySelector(selector);
  const bounds = element => element?.getBoundingClientRect();
  const hit = element => {
    const rect = bounds(element);
    return !!rect?.width && !!rect.height && element.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
  };
  const brand = find('.achbit-gui-sidebar-brand .achbit-gui-brand');
  const group = find('.achbit-gui-sidebar-brand [role="radiogroup"]');
  const brandRect = bounds(brand), groupRect = bounds(group);
  const header = find('.achbit-gui-sidebar-brand');
  const style = getComputedStyle(header);
  const available = bounds(header).width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  const rail = bounds(find('.achbit-gui-navigation-body'));
  const toggle = find('.achbit-gui-navigation-toggle');
  const readerTab = find('.reader-tab--active [role=tab]');
  const title = find('.achbit-gui-titlebar .local-agent__heading strong');
  const windowBox = bounds(find('.window-controls'));
  const toolbar = bounds(find('.achbit-gui-navigation-controls'));
  const titleBox = bounds(title);
  const overlaps = (a, b) => a && b && Math.min(a.right, b.right) > Math.max(a.left, b.left) &&
    Math.min(a.bottom, b.bottom) > Math.max(a.top, b.top);
  return {
    opened: toggle.getAttribute('aria-expanded') === 'true', gap: brandRect && groupRect ? groupRect.left - brandRect.right : null,
    brandWidth: brandRect?.width ?? 0, brandText: brand?.textContent.trim(),
    brandFits: !!(brandRect?.width && brandRect.height && rail && brandRect.left >= rail.left && brandRect.right <= rail.right
      && brand.scrollWidth <= brand.clientWidth && !brand.querySelector('svg')),
    centerOffset: brandRect && groupRect ? Math.abs(brandRect.y + brandRect.height / 2 - groupRect.y - groupRect.height / 2) : null,
    available, belowBrand: !!(brandRect && groupRect && groupRect.top >= brandRect.bottom && Math.abs(groupRect.left-brandRect.left) <= 0.5),
    groupFits: !!(groupRect?.width && rail && groupRect.left >= rail.left && groupRect.right <= rail.right),
    labels: group ? Array.from(group.querySelectorAll('label'), l => l.textContent.trim()) : [],
    optionsHit: !!group && [...group.querySelectorAll('input')].every(hit),
    groupsVisible: [...document.querySelectorAll('.project-collaboration-control [role=radiogroup]')].filter(g => !!bounds(g)?.width).length,
    topbarModes: document.querySelectorAll('.achbit-gui-navigation-controls .project-collaboration-control,.achbit-gui-titlebar .project-collaboration-control').length,
    toolbarHit: hit(toggle) && ['back','forward'].every(action => hit(find('[data-ui-action="navigation.toolbar.' + action + '"]'))),
    toolbarHeight: toolbar.height, toolbarInset: toolbar.left,
    windowHit: !windowBox?.width || hit(find('.window-control--close')),
    readerHit: !!readerTab && [readerTab, ...['toggle','toggle-tree','toggle-expanded'].map(action => find('[data-ui-action="reader.controls.' + action + '"]'))].every(hit),
    readerTabWidth: bounds(readerTab)?.width ?? 0, titleWidth: titleBox?.width ?? 0,
    titleClipped: !!title && title.scrollWidth > title.clientWidth,
    titleOverlapsControls: !!(overlaps(titleBox, toolbar) || overlaps(titleBox, windowBox)),
    overflow: document.documentElement.scrollWidth - innerWidth,
  };
}

export async function checkSidebarMode({ navigate, cmd, evaluate, until, click, frame, record }) {
  const toggle = '.achbit-gui-navigation-toggle';
  const group = '.achbit-gui-sidebar-brand [role=radiogroup]';
  const currentSelection = role => `document.querySelector('${group} input:checked')?.value === '${role}'`;
  const isOpen = () => evaluate(`document.querySelector('${toggle}').getAttribute('aria-expanded') === 'true'`);
  const setOpen = async open => {
    if (await isOpen() !== open) await click(toggle);
    await frame();
    await waitForNavigationLayout(evaluate);
  };
  const geometry = () => evaluate(`(${sidebarModeLayout.toString()})()`);
  for (const language of ['zh-CN','en-US']) {
    const labels = language === 'zh-CN' ? ['对话','协作'] : ['Chat','Team'];
    const title = (language === 'zh-CN' ? '长期项目中的会话标题与导航布局' : 'Long conversation title and project navigation ').repeat(10);
    for (const width of [335,390,755,1420]) {
      await cmd('Emulation.setDeviceMetricsOverride',{width,height:800,deviceScaleFactor:1,mobile:false});
      for (const scene of ['chat','reader']) {
        if (scene === 'chat') {
          await navigate('send-echo',{scene:'navigation',language,title});
          await until(`document.querySelector('.achbit-gui-titlebar .local-agent__heading strong')?.textContent === ${JSON.stringify(title.trim())} || document.querySelector('.achbit-gui-titlebar .local-agent__heading strong')?.textContent === ${JSON.stringify(title)}`);
        } else {
          await navigate('reader-workbench',{language});
          await until("document.querySelector('.reader-tab--active [role=tab]')");
        }
        for (const chrome of ['custom','nativeOverlay']) {
          await evaluate(`document.documentElement.dataset.achbitWindowChrome=${JSON.stringify(chrome)};document.querySelector('.window-controls').style.display=${chrome === 'custom' ? "''" : "'none'"}`);
          await setOpen(false);
          const folded = await geometry();
          if (width > 744) assert.equal(folded.brandWidth, 0, JSON.stringify(folded));
          assert.equal(folded.groupsVisible,0,JSON.stringify({width,scene,language,chrome,folded}));
          assert.ok(folded.toolbarHit && folded.windowHit && !folded.overflow && !folded.topbarModes, JSON.stringify(folded));
          if (scene === 'reader') assert.ok(folded.readerHit && folded.readerTabWidth>0,JSON.stringify({width,chrome,folded}));
          else assert.ok(folded.titleWidth>=80 && folded.titleClipped && !folded.titleOverlapsControls,JSON.stringify({width,chrome,folded}));
          await setOpen(true);
          const expanded = await geometry();
          for (const state of [folded, expanded]) {
            assert.equal(state.toolbarHeight, 32);
            assert.equal(state.toolbarInset, chrome === 'nativeOverlay' ? 84 : 14);
          }
          assert.equal(expanded.groupsVisible,1);
          assert.deepEqual(expanded.labels,labels);
          assert.equal(expanded.brandText, 'Achbit');
          const aligned = expanded.available <= 162 ? expanded.belowBrand : expanded.centerOffset <= 0.5 && expanded.gap >= 0;
          assert.ok(expanded.brandFits && expanded.groupFits && aligned, JSON.stringify(expanded));
          assert.ok(expanded.optionsHit && !expanded.overflow && !expanded.topbarModes, JSON.stringify(expanded));
          if (width>744 && scene==='reader') assert.ok(expanded.readerHit,JSON.stringify(expanded));
          if (width>744 && scene==='chat') assert.ok(expanded.titleWidth>0 && !expanded.titleOverlapsControls,JSON.stringify(expanded));
          if (scene === 'chat') {
            for (const role of ['planner','standard']) {
              await click(group + ' input[value=' + role + ']');
              await until(currentSelection(role));
              if (role === 'planner') {
                await until("document.querySelector('.project-rail-expanded .project-rail-heading')");
                assert.equal(await evaluate("!!document.querySelector('#project-work-open, [data-project-manage]')"), false);
              }
            }
            const commands = await evaluate("window.echoFixture.attempts().slice(-2).map(c=>[c.sessionId,c.type,c.role])");
            assert.deepEqual(commands,[['session:echo','session.collaboration.set','planner'],['session:echo','session.collaboration.set','standard']]);
          }
          await record(`sidebar-mode-${language}-${width}-${scene}-${chrome}`,{language,width,scene,chrome,folded,expanded},true);
        }
      }
    }
  }
}
