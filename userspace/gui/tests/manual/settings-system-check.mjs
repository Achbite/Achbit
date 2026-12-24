import assert from 'node:assert/strict';

// Exercise the separately built desktop document. Only the two shell actions are substituted.
export async function checkCompletionWindow({ navigateEntry, evaluate, cmd, click, until, key, record }) {
  const { identifier } = await cmd('Page.addScriptToEvaluateOnNewDocument', {source: `window.reminderCalls=[];window.__TAURI__={core:{invoke:async(command,args)=>{window.reminderCalls.push([command,args]);if(window.failOpen&&command==='achbit_open_completion')throw Error('fixture_open_failed')}}};`});
  try {
    await cmd('Emulation.setDeviceMetricsOverride', { width:360, height:116, deviceScaleFactor:1, mobile:false });
    for (const dark of [false,true]) {
      const subject=dark?'Review the shared frontend design guidelines and all settings pages':'整理前端构建与界面规范';
      const session='session:design-review-7f1a';
      const params={ session, body:subject, title:dark?'Task completed':'任务已完成', open:dark?'Open conversation':'查看会话', dismiss:dark?'Dismiss':'关闭提醒', appearance:JSON.stringify({dark,language:dark?'en-US':'zh-CN',scale:dark?18/14:1}) };
      await navigateEntry('/built-reminder/completion.html', params);
      await until('document.querySelector("#open")');
      const visual=await evaluate(`(()=>{const open=document.querySelector('#open'),close=document.querySelector('#dismiss'),r=close.getBoundingClientRect();return {theme:document.documentElement.dataset.theme,lang:document.documentElement.lang,subject:document.querySelector('#body').textContent,identity:document.querySelector('#id').title,openedWithFocus:document.activeElement===open||document.activeElement===close,initialCalls:window.reminderCalls.length,size:[r.width,r.height],fits:r.right<=innerWidth&&r.bottom<=innerHeight&&document.documentElement.scrollWidth===innerWidth&&document.documentElement.scrollHeight<=innerHeight+1,contextColor:getComputedStyle(document.querySelector('.reminder-context')).color,background:getComputedStyle(document.body).backgroundColor}})()`);
      await key('Tab'); const focus=await evaluate('document.activeElement.id'); await key('Enter');
      await key('Escape'); await click('#dismiss'); const calls=await evaluate('window.reminderCalls');
      await evaluate('document.activeElement.blur()'); await cmd('Input.dispatchMouseEvent',{type:'mouseMoved',x:1,y:1});
      await record('completion-window-'+(dark?'dark':'light'),{...visual,focus,calls},visual.theme===(dark?'dark':'light')&&visual.lang===(dark?'en-US':'zh-CN')&&visual.fits&&visual.size.every(n=>n>=24)&&!visual.openedWithFocus&&!visual.initialCalls&&visual.subject===subject&&visual.identity===session&&focus==='open'&&calls.length===3&&calls[0][0]==='achbit_open_completion'&&calls[0][1].sessionId===session&&calls[1][0]==='achbit_dismiss_completion'&&calls[2][0]==='achbit_dismiss_completion');
      await evaluate('window.failOpen=true'); await click('#open'); await until('document.querySelector("#error").textContent.includes("fixture_open_failed")');
    }
  } finally { await cmd('Page.removeScriptToEvaluateOnNewDocument',{identifier}); }
}

// Cross the production settings navigation and measure the active pane, not the window width.
async function checkStorageEntry({ evaluate, click, key, until, frame, type, record }, mode, nav, search) {
  await evaluate(`(() => {
    const read = window.fetch;
    const gate = new Promise(resolve => { window.finishScan = resolve; });
    window.scanCount = 0;
    window.fetch = async (input, init) => {
      const url = new URL(String(input), location.href);
      if (url.pathname === '/api/conversation/storage/overview' && !url.searchParams.has('light')) {
        if (++window.scanCount === 1) {
          await gate;
          throw new Error('fixture_scan_unavailable');
        }
      }
      return read(input, init);
    };
  })()`);
  const openList = async () => {
    const manage = '.storage-page .settings-group [data-ui-action$="manage.all"]';
    await until(`document.querySelector('${manage}:enabled')`);
    await click(manage);
    await until("document.querySelector('.storage-sheet--manager .storage-summary-total')");
    await key('Escape');
    await until("!document.querySelector('.storage-sheet--manager')");
  };
  await click(nav);
  await until('window.scanCount > 0');
  await openList();
  await type(search, 'gui.diffLayout');
  await until("document.querySelectorAll('.settings-search-result').length===1");
  await key('Escape');
  await until("document.querySelector('#setting-page-storage:not([hidden])')");
  await frame();
  const scans = await evaluate('window.scanCount');
  await record('storage-list-during-scan-'+mode, { scans }, scans === 1);
  await evaluate('window.finishScan()');
  await until("document.querySelector('.storage-scan [role=alert]')");
  await openList();
  await click('.settings-nav-group > button[data-page="files"]');
  await until("document.querySelector('#setting-page-files:not([hidden])')");
  await click(nav);
  await until("document.querySelector('.storage-usage') && document.querySelector('.storage-heading h3').innerText.includes('4 KB')");
  const reentry = await evaluate('window.scanCount');
  await record('storage-reentry-after-failure-'+mode, { reentry }, reentry === 2);
}

async function checkPetSize({ cmd, evaluate, click, frame, key, record }, mode) {
  const trigger = '.settings-pet-size__trigger', input = '.settings-pet-size input[type=range]';
  const inspect = () => evaluate(`(() => {
    const button = document.querySelector('${trigger}'), slider = document.querySelector('${input}');
    const popup = slider?.closest('[popover]'), rect = popup?.getBoundingClientRect();
    return { label: button?.innerText.trim(), open: button?.getAttribute('aria-expanded'),
      slider: !!slider?.getClientRects().length, thumb: slider?.value, writes: window.marketplaceFixture.sizeWrites,
      focus: document.activeElement === slider ? 'slider' : document.activeElement === button ? 'trigger' : null,
      fits: !!rect && rect.top >= 0 && rect.left >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight
        && popup.scrollWidth === popup.clientWidth };
  })()`);
  const initial = await inspect();
  await record('settings-size-collapsed-' + mode, initial, initial.open === 'false' && !initial.slider && initial.label === '100%');
  if (!initial.open) return;
  await click(trigger);
  const opened = await inspect();
  const { x, y, width } = await evaluate(`(() => { const r = document.querySelector('${input}').getBoundingClientRect();
    return {x:r.x, y:r.y+r.height/2, width:r.width}; })()`);
  const mouse = (type, fraction) => cmd('Input.dispatchMouseEvent', { type, x:x+8+(width-16)*fraction, y,
    button:'left', buttons:type==='mouseReleased' ? 0 : 1, clickCount:1 });
  await mouse('mousePressed', .2);
  await mouse('mouseMoved', .8);
  await frame();
  const preview = await inspect();
  await mouse('mouseReleased', .8);
  await frame();
  const saved = await inspect();
  await record('settings-size-drag-' + mode, { opened, preview, saved },
    opened.open === 'true' && opened.fits && opened.slider && preview.label === '175%' && !preview.writes.length
      && saved.writes.join() === '175' && saved.thumb === '175');
  await key('Escape');
  const closed = await inspect();
  await evaluate(`document.querySelector('${trigger}').focus()`);
  await key('Enter');
  const reopened = await inspect();
  await key('Home');
  await key('End');
  await key('Escape');
  const high = await inspect();
  await click(trigger);
  await click('.settings-pet-size__reset');
  await click('.settings-pet-size .settings-field__label');
  const reset = await inspect();
  await record('settings-size-keyboard-' + mode, { closed, reopened, high, reset },
    !closed.slider && reopened.focus === 'slider' && reopened.thumb === '175'
      && high.label === '200%' && !high.slider && high.focus === 'trigger'
      && reset.writes.join() === '175,75,200,100' && reset.label === '100%' && !reset.slider);
}

async function checkCustomInstructions({ evaluate, click, type, key, record }, mode, language) {
  const row = '#setting-page-agent .settings-field--instructions';
  const edit = row + ' .settings-field__edit-prompt', editor = row + ' textarea';
  const actions = row + ' .settings-field__edit-actions button';
  const draft = 'Keep answers concise.\n保留代码原文。';
  await evaluate(`document.querySelector('${row}').scrollIntoView({block:'center'})`);
  const initial = await evaluate(`(() => {
    const field = document.querySelector('${row}'), edit = field.querySelector('button');
    return { title: field.querySelector('.settings-field__label').innerText, edit: edit.innerText,
      collapsed: !field.querySelector('textarea'), line: getComputedStyle(field).borderTopWidth,
      inline: edit.getBoundingClientRect().left >= field.querySelector('.settings-field__main').getBoundingClientRect().right };
  })()`);
  const chinese = language === 'zh-CN';
  await record('settings-instructions-' + mode, initial, initial.collapsed && initial.inline && initial.line === '0px'
    && initial.title === (chinese ? '自定义指令' : 'Custom instructions') && initial.edit === (chinese ? '编辑' : 'Edit'));
  await click(edit);
  const opened = await evaluate(`document.activeElement === document.querySelector('${editor}') && document.querySelector('${actions}').disabled`);
  await type(editor, draft);
  await key('Escape');
  const guarded = await evaluate(`document.querySelector('${editor}')?.value === ${JSON.stringify(draft)} && window.marketplaceFixture.guards().length > 0`);
  await click(actions + ':last-child');
  const cancelled = await evaluate(`document.activeElement === document.querySelector('${edit}') && window.marketplaceFixture.instructionWrites.length === 0`);
  await click(edit);
  const restored = await evaluate(`document.querySelector('${editor}').value === ''`);
  await type(editor, draft);
  await evaluate('window.marketplaceFixture.rejectInstructions = true');
  await click(actions + ':first-child');
  const retained = await evaluate(`document.querySelector('${editor}')?.value === ${JSON.stringify(draft)}
    && document.querySelector('${row} [role=alert]')?.innerText === 'fixture_instruction_write_failed'`);
  const feedback = await evaluate(`(() => {
    const alert = document.querySelector('${row} [role=alert]');
    return { error: getComputedStyle(alert).color, description: getComputedStyle(alert.parentElement).color };
  })()`);
  await record('settings-instructions-retry-' + mode, { opened, guarded, cancelled, restored, retained, feedback },
    opened && guarded && cancelled && restored && retained && feedback.error !== feedback.description);
  await click(editor);
  await key('Enter', 'Enter', 2);
  const saved = await evaluate(`document.activeElement === document.querySelector('${edit}') && !window.marketplaceFixture.guards().length`);
  await click(edit);
  const reopened = await evaluate(`document.querySelector('${editor}').value`);
  const writes = await evaluate('window.marketplaceFixture.instructionWrites');
  await record('settings-instructions-saved-' + mode, { saved, reopened, writes },
    saved && reopened === draft && writes.length === 2 && writes.every(value => value === draft));
  await key('Escape');
}

async function checkSettingGroups({ evaluate, record }, page, mode) {
  const expected = { general: [4, 2, 1, 3], gui: [0, 0, 1], agent: [7, 3, 3], permissions: [2, 2] }[page];
  if (!expected) return;
  const groups = await evaluate(`[...document.querySelectorAll('#setting-page-${page} .settings-group')]
    .filter(el => el.getClientRects().length && !el.closest('details'))
    .map(group => {
      const heading = group.querySelector(':scope > h3'), anchor = (heading ?? group).getBoundingClientRect();
      const fields = [...group.querySelectorAll('.settings-field')].filter(el => !el.closest('details') && el.getClientRects().length);
      const controls = fields.map(row => row.querySelector('.settings-field__control > :is(select, input[type=number], .settings-switch, .settings-pet-size__trigger)')).filter(Boolean);
      return { name: heading?.innerText ?? group.getAttribute('aria-label'), heading: !!heading, count: fields.filter(row => row.querySelector('.settings-field__title-row')).length,
        aligned: fields.every(row => anchor && Math.abs(row.getBoundingClientRect().left - anchor.left) <= 1),
        flush: controls.every(e => Math.abs(e.getBoundingClientRect().right - e.closest('.settings-field').getBoundingClientRect().right) <= 1),
        quiet: [group, ...fields].every(row => getComputedStyle(row).borderBlockWidth === '0px') };
    })`);
  await record('settings-groups-' + page + '-' + mode, groups,
    groups.length === expected.length && groups.every((g, i) => g.name && g.heading === !['general', 'gui'].includes(page)
      && g.count === expected[i] && g.aligned && g.flush && g.quiet));
}

async function checkCompletionSound({ evaluate, until, click, cmd, key, onFileChooser, record }, mode) {
  const row = '#setting-page-general .settings-field:has(input[type=file])';
  const trigger = '[data-ui-action="settings.completionSound.open"]';
  const picker = `document.querySelector('${trigger}')`;
  const choice = id => `[data-ui-action="settings.completionSound.select"][data-choice="${id}"]`;
  const custom = mode === 'light' ? '自定义音频' : 'Custom audio';
  const standard = mode === 'light' ? '柔和叮咚' : 'Soft ding-dong';
  await until(`${picker}?.textContent === '${custom}' && !${picker}.disabled`);
  await evaluate(`(() => {
    ${picker}.scrollIntoView({block:'center'});
    const invoke = window.__TAURI__.core.invoke;
    window.soundCalls = [];
    window.__TAURI__.core.invoke = (command, args) => {
      if (command === 'achbit_preview_completion_sound') window.soundCalls.push('preview');
      if (command === 'achbit_set_completion_sound') window.soundCalls.push(args.data);
      return invoke(command, args);
    };
  })()`);
  const actual = await evaluate(`(() => {
    const control = ${picker}, button = document.querySelector('${row} button');
    const label = document.querySelector('${row} .settings-field__label');
    return { buttons: document.querySelectorAll('${row} button').length,
      aligned: Math.abs(label.getBoundingClientRect().left - label.closest('.settings-field').getBoundingClientRect().left) <= 1,
      fits: control.getBoundingClientRect().right <= innerWidth && button.getBoundingClientRect().left >= 0 };
  })()`);
  await record('sound-custom-' + mode, actual, actual.buttons === 2 && actual.fits && actual.aligned);
  await click('[data-ui-action="settings.completionSound.preview"]');
  await until(`!${picker}.disabled`);
  // Observe a real browser file chooser request. A click event alone may lack user activation.
  const opened = [];
  const stop = onFileChooser(event => opened.push(event));
  await cmd('Page.setInterceptFileChooserDialog', { enabled: true });
  try {
    await click(trigger);
    const options = await evaluate(`[...document.querySelectorAll('${row} [role=option]')].map(el => el.dataset.choice)`);
    await record('sound-options-' + mode, { options }, options.join(',') === 'default,custom,choose');
    await click(choice('choose'));
    await until(`${picker}.getAttribute('aria-expanded') === 'false' && ${picker}.textContent === '${custom}'`);
    await cmd('DOM.setFileInputFiles', { backendNodeId: opened[0]?.backendNodeId, files: [] });
    await evaluate(`${picker}.focus()`);
    await key(' '); await key('ArrowDown'); await key('Enter');
    await until(`${picker}.getAttribute('aria-expanded') === 'false' && ${picker}.textContent === '${custom}'`);
    await cmd('DOM.setFileInputFiles', { backendNodeId: opened[1]?.backendNodeId, files: [] });
    await click(trigger);
    await click(choice('default'));
    await until(`${picker}.textContent === '${standard}' && !${picker}.disabled`);
    await click(trigger);
    await click(choice('choose'));
    await until(`${picker}.getAttribute('aria-expanded') === 'false' && ${picker}.textContent === '${standard}'`);
    await cmd('DOM.setFileInputFiles', { backendNodeId: opened[2]?.backendNodeId, files: [] });
  } finally {
    stop();
    await cmd('Page.setInterceptFileChooserDialog', { enabled: false });
  }
  const calls = await evaluate('window.soundCalls');
  await record('sound-default-' + mode, { calls, opened }, opened.length === 3
    && opened.every(event => event.mode === 'selectSingle' && event.backendNodeId === opened[0].backendNodeId)
    && JSON.stringify(calls) === JSON.stringify(['preview', null]));
}

export async function checkSettingsPages(controls) {
  const { navigate, evaluate, cmd, click, until, frame, record } = controls;
  const pages = ['general', 'gui', 'files', 'storage', 'agent', 'members', 'llm', 'permissions', 'plugins', 'about'];
  for (const [mode, viewport, language, font] of [['light',1120,'zh-CN','normal'], ['dark',620,'en-US','large']]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width: viewport, height: 780, deviceScaleFactor: 1, mobile: false });
    await navigate('settings-layout', { fullSettings: '1', theme: mode, lang: language, font });
    const search = '.settings-search input';
    await controls.type(search, 'gui.diffLayout');
    await until("document.querySelectorAll('.settings-search-result').length===1");
    await controls.key('Escape');
    await until(`document.querySelector('${search}').value==='' && document.activeElement===document.querySelector('${search}')`);
    await controls.type(search, language === 'zh-CN' ? '并排' : 'side by side');
    await until("document.querySelectorAll('.settings-search-result').length===1");
    const field = await evaluate(`(() => {
      const el = document.querySelector('.settings-search'), style = getComputedStyle(el), input = el.querySelector('input');
      return { icon: Boolean(el.querySelector('svg')), label: input.getAttribute('aria-label'), text: el.innerText.trim(),
        radius: parseFloat(style.borderRadius), height: el.getBoundingClientRect().height, value: input.value };
    })()`);
    await record('settings-search-'+mode,field,field.icon && !!field.label && !field.text && field.radius >= field.height/2);
    await controls.key('Enter');
    const layout = '#setting-page-files select[aria-label="' + (language === 'zh-CN' ? '差异布局' : 'Diff layout') + '"]';
    await until(`document.querySelector('${layout}')?.value==='inline' && document.querySelector('[data-page="files"][aria-current]')`);
    await evaluate(`(() => { const el=document.querySelector('${layout}'); el.value='split'; el.dispatchEvent(new Event('change',{bubbles:true})); })()`);
    await until(`document.querySelector('${layout}')?.value==='split' && !document.querySelector('${layout}').disabled`);
    for (const page of pages) {
      const nav = `.settings-nav-group > button[data-page="${page}"]`;
      await evaluate(`document.querySelector('${nav}').scrollIntoView({block:'nearest',inline:'nearest'})`);
      if (page === 'storage') await checkStorageEntry(controls, mode, nav, search);
      else await click(nav);
      await until(`document.querySelector('#setting-page-${page}:not([hidden]) h2')`);
      await checkSettingGroups(controls, page, mode);
      if (page === 'general') await checkCompletionSound(controls, mode);
      if (page === 'files') await until(`document.querySelector('${layout}').value==='split'`);
      if (page === 'gui') {
        await checkPetSize(controls, mode);
        const rows = await evaluate(`[...document.querySelectorAll(
          '#setting-page-gui :is(.settings-appearance__group, .settings-appearance__setting, .appearance-theme-library, .settings-appearance__pets .settings-field, .appearance-reasoning-control)'
        )].map(row => [getComputedStyle(row).borderTopWidth, getComputedStyle(row).borderBottomWidth])`);
        await record('settings-appearance-no-dividers-' + mode, { rows },
          rows.length >= 6 && rows.every(([top, bottom]) => top === '0px' && bottom === '0px'));
      }
      if (page === 'agent') await checkCustomInstructions(controls, mode, language);
      if (page === 'permissions') {
        const env = '#setting-page-permissions details#setting-page-environment';
        await until(`document.querySelector('${env} > summary')`);
        if (!await evaluate(`document.querySelector('${env}').open`)) await click(env+' > summary');
        await until(`document.querySelector('${env}[open] > button')?.getClientRects().length > 0`);
        const facts = await evaluate(`(() => {
          const detail = document.querySelector('${env}');
          return {heading:detail.querySelector('summary').innerText, fields:detail.querySelectorAll('dd').length,
            refresh:detail.querySelector(':scope > button').innerText, border:getComputedStyle(detail).borderBottomWidth};
        })()`);
        await record('settings-environment-'+mode, facts, !!facts.heading && facts.fields>=2 && !!facts.refresh && facts.border==='0px');
      }
      if (page === 'members') {
        const registry = '#setting-page-members .project-registry-table';
        await until(`document.querySelector('${registry} td[role=status], ${registry} td [role=status]')`);
        const empty = await evaluate(`(() => {
          const table=document.querySelector('${registry}'), cell=table.querySelector('tbody td');
          return {columns:table.querySelectorAll('th[scope=col]').length, span:cell.colSpan, center:getComputedStyle(cell).textAlign,
            selectable:table.querySelectorAll('tbody button').length};
        })()`);
        await record('settings-empty-agents-'+mode, empty, empty.columns===4 && empty.span===4 && empty.center==='center' && empty.selectable===0);
        const link = '.project-registry-settings-link';
        const entryIcons = await evaluate(`document.querySelector('${link}').querySelectorAll('svg').length`);
        await click(link);
        await until("document.querySelector('.collaboration-settings h2')");
        await frame();
        const highlighted = await evaluate("Boolean(document.querySelector('.collaboration-settings[data-settings-revealed], .collaboration-settings [data-settings-revealed]'))");
        await record('team-settings-navigation-'+mode, {entryIcons,highlighted}, entryIcons===1 && !highlighted);
        await controls.key('Escape');
        await until(`document.activeElement === document.querySelector('${link}')`);
      }
      if (page === 'llm') await until(`document.querySelector('#setting-page-llm .model-connection-open')`);
      if (page === 'plugins') await until(`document.querySelector('#setting-page-plugins .plugin-manager__summary')`);
      await frame();
      const actual = await evaluate(`(()=>{const page=document.querySelector('#setting-page-${page}'), body=page.closest('.settings-body'), r=body.getBoundingClientRect();const all=[...page.querySelectorAll('button,input:not([hidden]),select,textarea,a[href],summary')].filter(e=>e.getClientRects().length&&e.getBoundingClientRect().width>0);return {title:page.querySelector('h2').innerText, headingSize:getComputedStyle(page.querySelector('h2')).fontSize, navSelected:document.querySelector('${nav}').getAttribute('aria-current'), visiblePages:document.querySelectorAll('.settings-page:not([hidden])').length, bodyWidth:body.clientWidth, overflow:body.scrollWidth-body.clientWidth, navOverflow:document.querySelector('.settings-nav').scrollWidth-document.querySelector('.settings-nav').clientWidth, actions:all.length, outside:all.filter(e=>{const q=e.getBoundingClientRect();return q.left<r.left-1||q.right>r.right+1}).map(e=>e.getAttribute('aria-label')||e.textContent.slice(0,40)), alerts:[...page.querySelectorAll('[role=alert]')].map(e=>e.innerText.trim()).filter(Boolean)};})()`);
      // The current page uses a shaded row, not an accent strip. Check the painted
      // pixels just inside the left edge against the same row's empty right inset.
      if (page === 'permissions') {
        const box = await evaluate(`(() => {const r=document.querySelector('${nav}').getBoundingClientRect();return {x:Math.ceil(r.left),y:Math.floor(r.top+r.height/2),width:Math.floor(r.width)-1,height:1,scale:1}})()`);
        const {data} = await cmd('Page.captureScreenshot',{format:'png',clip:box});
        actual.uniformSelection = await evaluate(`(async()=>{const img=new Image();img.src='data:image/png;base64,${data}';await img.decode();const c=document.createElement('canvas');c.width=img.width;c.height=1;const ctx=c.getContext('2d');ctx.drawImage(img,0,0);const pixel=x=>ctx.getImageData(x,0,1,1).data.join(',');const selected=document.querySelector('${nav}'),other=document.querySelector('.settings-nav-item:not([aria-current])');return pixel(2)===pixel(img.width-6) && getComputedStyle(selected).backgroundColor!==getComputedStyle(other).backgroundColor})()`);
      }
      const choices = {gui: '.settings-theme-card', members: '#setting-page-members .ac-segmented-control button', plugins: '.plugin-manager__nav button'}[page];
      if (choices) actual.sameSelection = await evaluate(`(async()=>{const a=document.querySelector('${choices}[aria-pressed=true]'),b=document.querySelector('${nav}');
        const painted=a.querySelector('.settings-theme-label') || a;
        await Promise.all([a,b,painted].flatMap(el=>el.getAnimations().map(t=>t.finished)));
        if (a.matches('.settings-theme-card')) {
          const check = a.querySelector('.settings-selection-check');
          if (painted===a || !check || getComputedStyle(check).visibility!=='visible' ||
            [...document.querySelectorAll('.settings-theme-card[aria-pressed=false] .settings-selection-check')].some(e=>getComputedStyle(e).visibility!=='hidden')) return false;
        }
        return getComputedStyle(painted).backgroundColor===getComputedStyle(b).backgroundColor})()`);
      await record(`settings-${page}-${mode}`,actual,actual.sameSelection!==false && actual.uniformSelection!==false && !!actual.title && actual.navSelected==='page' && actual.visiblePages===1 && actual.actions>0 && actual.overflow<=1 && actual.navOverflow<=1 && !actual.outside.length && !actual.alerts.length);
      if (page === 'llm') await checkModelSourceSelection(controls, mode, nav);
    }
  }
  await cmd('Emulation.setDeviceMetricsOverride', { width:1200, height:900, deviceScaleFactor:1, mobile:false });
}

async function checkModelSourceSelection({ evaluate, cmd, click, key, until, frame, record }, mode, nav) {
  const catalog = '[data-ui-action="settings.model-picker.catalog"]', custom = '[data-ui-action="settings.model-picker.custom"]';
  const option = '.model-picker-list [role=option]', reduced = {name:'prefers-reduced-motion',value:'reduce'};
  await cmd('Emulation.setEmulatedMedia', {features:[reduced]});
  try {
    await click('#setting-page-llm .model-connection-open'); await until('document.querySelector(".model-heading.model-divider button")');
    await click('.model-heading.model-divider button'); await until(`document.querySelectorAll('${option}').length===2`);
    // Sample empty insets on the actual painted control. A bottom or side accent fails even when the computed fill matches.
    const surface = async (selected, other) => {
      const state = await evaluate(`(() => {const el=document.querySelector('${selected}'), s=getComputedStyle(el), r=el.getBoundingClientRect();
        return {selected:el.getAttribute('aria-pressed'),other:document.querySelector('${other}').getAttribute('aria-pressed'),
          fill:s.backgroundColor,otherFill:getComputedStyle(document.querySelector('${other}')).backgroundColor,navFill:getComputedStyle(document.querySelector('${nav}')).backgroundColor,
          radius:parseFloat(s.borderRadius),padding:[parseFloat(s.paddingLeft),parseFloat(s.paddingRight)],
          clip:{x:Math.ceil(r.left),y:Math.ceil(r.top),width:Math.floor(r.right)-Math.ceil(r.left),height:Math.floor(r.bottom)-Math.ceil(r.top),scale:1}}})()`);
      const {data} = await cmd('Page.captureScreenshot',{format:'png',clip:state.clip});
      state.flat = await evaluate(`(async()=>{const image=new Image();image.src='data:image/png;base64,${data}';await image.decode();
        const c=document.createElement('canvas'), w=c.width=image.width,h=c.height=image.height,ctx=c.getContext('2d');ctx.drawImage(image,0,0);
        const painted=ctx.getImageData(0,0,w,h).data;
        ctx.fillStyle=${JSON.stringify(state.fill)};ctx.fillRect(0,0,1,1);const expected=ctx.getImageData(0,0,1,1).data;
        const matches=(x,y)=>expected.every((v,i)=>painted[(y*w+x)*4+i]===v), inset=Math.ceil(${state.radius})+1;
        // Check the straight portions of all four painted edges, excluding only their rounded corners.
        for(let x=inset;x<w-inset;x++) if(![0,1,h-2,h-1].every(y=>matches(x,y)))return false;
        for(let y=inset;y<h-inset;y++) if(![0,1,2,w-3,w-2,w-1].every(x=>matches(x,y)))return false;
        // Probe inside the padding as well as the edges.
        return [Math.floor(${state.padding[0]}/2),w-1-Math.floor(${state.padding[1]}/2)].every(x=>matches(x,h-3))})()`);
      return state;
    };
    const correct = s => s.selected==='true' && s.other==='false' && s.fill!==s.otherFill && s.fill===s.navFill && s.flat;
    await click(catalog); const initial = await surface(catalog, custom); // includes the selected-hover state
    await click(option); await key('End');
    const row = await evaluate(`(()=>{const el=document.querySelector('${option}[aria-selected=true]');return {name:el.querySelector('code').textContent,
      focused:document.activeElement===el,checked:getComputedStyle(el.querySelector('.model-picker-candidate__check')).visibility==='visible',
      fill:getComputedStyle(el).backgroundColor}})()`);
    await record('model-source-catalog-'+mode,{initial,row},correct(initial) && row.focused && row.checked && row.fill===initial.fill && row.name==='reference-large');
    await click(catalog); await key('Tab'); await key('Enter');
    const keyboard = await evaluate(`(() => {
      const el=document.querySelector('${custom}'), style=getComputedStyle(el);
      return document.activeElement===el && el.matches(':focus-visible') && style.outlineStyle==='solid'
        && parseFloat(style.outlineWidth)>=2 && parseFloat(style.outlineOffset)<0 && style.outlineColor!==style.backgroundColor
        && !!document.querySelector('.model-picker-body.model-services:not([hidden])');
    })()`);
    // The inset focus ring intentionally paints over the selected surface. Inspect its entire fill after focus leaves.
    await key('Tab');
    const switched = await surface(custom,catalog);
    await key('Tab','Tab',8);
    assert.ok(await evaluate(`document.activeElement===document.querySelector('${custom}')`));
    await record('model-source-custom-'+mode,{switched,keyboard},correct(switched) && keyboard);
    if (mode==='light') {
      await cmd('Emulation.setEmulatedMedia',{features:[reduced,{name:'forced-colors',value:'active'}]}); await frame();
      const contrast = await evaluate(`(()=>{const el=document.querySelector('${custom}'),s=getComputedStyle(el),other=getComputedStyle(document.querySelector('${catalog}'));
        return {active:matchMedia('(forced-colors:active)').matches,fill:s.backgroundColor,otherFill:other.backgroundColor,ink:s.color,navFill:getComputedStyle(document.querySelector('${nav}')).backgroundColor,focus:s.outlineStyle,width:s.outlineWidth}})()`);
      await record('model-source-forced-colors',contrast,contrast.active && contrast.fill===contrast.navFill && contrast.fill!==contrast.otherFill && contrast.ink!==contrast.fill && contrast.focus!=='none' && parseFloat(contrast.width)>0);
    } else {
      await cmd('Emulation.setDeviceMetricsOverride',{width:320,height:780,deviceScaleFactor:1,mobile:false}); await frame();
      const narrow=await evaluate(`(() => {const group=document.querySelector('.model-picker-tabs'),box=group.getBoundingClientRect();
        return [...group.querySelectorAll('button')].map(b=>{const r=b.getBoundingClientRect();return {label:b.innerText,
          inside:r.left>=box.left && r.right<=Math.min(box.right,innerWidth),hit:b.contains(document.elementFromPoint(r.x+r.width/2,r.y+r.height/2))};});})()`);
      await record('model-source-narrow-large-type',narrow,narrow.length===2 && narrow.every(b=>b.inside && b.hit));
      await cmd('Emulation.setDeviceMetricsOverride',{width:620,height:780,deviceScaleFactor:1,mobile:false}); await frame();
    }
    await key('Escape'); await until('!document.querySelector(".model-picker-backdrop[open]")');
  } finally { await cmd('Emulation.setEmulatedMedia',{features:[]}); }
}
