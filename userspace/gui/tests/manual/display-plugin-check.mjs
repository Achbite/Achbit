export async function checkDisplayPlugins({navigate, evaluate, until, record, click, cmd, key}) {
  await navigate('session-handoff', {displayPlugins: 'fault'});
  const view = '[data-ui-owner="region.workbench.layout"][data-ui-plugin="layout"]';
  const alert = '[data-ui-owner="region.workbench.layout"][role="alert"]';
  const settingsButton = '.achbit-gui-sidebar-settings';
  const composer = '[data-ui-action="composer.controls.input"]';
  const draft = 'draft during display recovery';
  await until(`document.querySelector('${settingsButton}') && document.querySelector('${composer}')`);
  await click(composer); await cmd('Input.insertText',{text:draft});
  await until(`document.querySelector('${composer}').value === '${draft}'`);
  for (const stage of ['apply', 'mount', 'invalid', 'update']) {
    await evaluate(`window.beforeDisplay = {button:document.querySelector('${settingsButton}'),title:document.querySelector('.achbit-gui-titlebar'),composer:document.querySelector('${composer}')}; displayFixture.reports.length=0; true`);
    await evaluate(`displayFixture.measurements(); displayFixture.enable('${stage === 'update' ? 'healthy' : stage}'); true`);
    if (stage === 'update') {
      await until(`document.querySelector('${view} .achbit-gui-titlebar')`);
      await evaluate('displayFixture.changeInput()');
    }
    await until(`document.querySelector('${alert}') && displayFixture.runtimeStatus === 'error' && displayFixture.reports.at(-1)?.status === 'error'`);
    const observed = await evaluate(`(()=>{
      const notice = document.querySelector('${alert}'), id = notice.dataset.uiInstance;
      return {error:notice.querySelector('pre').textContent, sameButton:beforeDisplay.button === document.querySelector('${settingsButton}'),
        sameTitle:beforeDisplay.title === document.querySelector('.achbit-gui-titlebar'),
        sameComposer:beforeDisplay.composer === document.querySelector('${composer}'), draft:document.querySelector('${composer}')?.value,
        windowReport:displayFixture.reports.at(-1),
        measurements:displayFixture.measurements().filter(r=>r.componentId===id && ['plugin.mount','plugin.update'].includes(r.event)).map(r=>[r.event,r.outcome]),
        browserErrors:displayFixture.browserErrors};
    })()`);
    const error = stage === 'invalid' ? 'UI renderer must return update and dispose functions.' : 'controlled ' + stage + ' failure';
    const failedEvent = stage === 'update' ? 'plugin.update' : 'plugin.mount';
    const honest = stage === 'apply' || observed.measurements.some(([name,status]) => name === failedEvent && status === 'failed');
    const noFalseSuccess = stage !== 'invalid' || !observed.measurements.some(([name,status]) => name === 'plugin.mount' && status === 'completed');
    const preserved = observed.sameButton && observed.sameTitle && observed.sameComposer && observed.draft === draft;
    if (stage === 'invalid') await record('display-invalid-fallback-visible',observed,preserved && honest && noFalseSuccess);
    if (stage === 'mount') {
      await click(settingsButton);
      await until(`document.querySelector('.achbit-gui-settings-panel')`);
      observed.settingsOpened = true;
      await click('.achbit-local-agent-settings__close');
      await until(`!document.querySelector('.achbit-gui-settings-panel')`);
    }
    await evaluate("displayFixture.stage='healthy'");
    await click(alert + ' button');
    await until(`displayFixture.runtimeStatus==='active' && document.querySelector('${view} .achbit-gui-titlebar')`);
    observed.retryMounted = true;
    await evaluate("displayFixture.enable('')");
    await until(`!displayFixture.runtimeStatus && document.querySelector('[data-ui-plugin="achbit.regions"] .achbit-gui-titlebar')`);
    await record('display-workbench-' + stage, observed, observed.error === error && observed.windowReport.error === error && preserved && honest && noFalseSuccess && !observed.browserErrors.length);
  }

  await navigate('session-handoff', {displayPlugins:'preview'});
  await click(settingsButton);
  await until(`[...document.querySelectorAll('.settings-nav-item')].some(button => button.textContent.trim() === 'Plugins')`);
  await evaluate(`[...document.querySelectorAll('.settings-nav-item')].find(button => button.textContent.trim() === 'Plugins').click()`);
  const previews = [];
  for (const id of ['theme', 'text']) {
    const section = '[id="setting-plugin-ui:/fixture/' + id + '"]';
    await until(`document.querySelector('${section} .plugin-manager__summary')`);
    await click(section + ' .plugin-manager__summary');
    const sample = section + ' .settings-disclosure:has(.settings-group)';
    await until(`document.querySelector('${sample}')`);
    await click(sample + ' > summary');
    if (id === 'text') await until(`document.querySelector('${sample} [data-example-message]')`);
    previews.push(await evaluate(`(()=>{
      const sample=document.querySelector('${sample} .settings-group');
      return {slot:sample.querySelector('code')?.textContent, details:sample.innerText,
        editors:sample.querySelectorAll('textarea').length,
        renderer:sample.querySelector('[data-example-message]')?.closest('[data-ui-plugin]').dataset.uiPlugin ?? null};
    })()`));
  }
  await record('display-plugin-details', previews, previews[0].slot === 'theme' && previews[0].editors === 0 && previews[0].renderer === null && /workbench/.test(previews[0].details) && previews[1].slot === 'message.plain' && previews[1].renderer === 'text');

  const focus = await evaluate(`(async()=>{
    const url = URL.createObjectURL(new Blob([displayFixture.controlsSource],{type:'text/javascript'}));
    const renderers = {};
    try { (await import(url)).default.apply({addStyle(){},register(slot,renderer){renderers[slot]=renderer}}); }
    finally { URL.revokeObjectURL(url); }
    const results = [];
    for (const slot of ['settings.navigation','reader.tree']) {
      const container=document.createElement('section'); document.body.append(container);
      const input=ids=>({kind:'region',locale:'en-US',data:slot === 'settings.navigation'
        ? {kind:'settingsNavigation',pages:ids.map(id=>({id,label:id})),searchQuery:'',activePage:'two'}
        : {kind:'resourceTree',filter:'',items:ids.map(id=>({id,name:id,kind:'file',depth:0})),showRuntime:false}});
      const view=renderers[slot](container,input(['one','two','three']),{actions:{}});
      const selected=container.querySelector('[data-item-id="two"]'); selected.focus();
      view.update(input(['one','two','three']));
      const stable=document.activeElement===selected && container.querySelector('[data-item-id="two"]')===selected;
      view.update(input(['one','three']));
      const survivor=document.activeElement?.dataset.itemId;
      view.update(input([])); const filter=document.activeElement===container.querySelector('input');
      results.push({slot,stable,survivor,filter}); view.dispose(); container.remove();
    }
    return results;
  })()`);
  await record('display-example-focus', focus, focus.every(item => item.stable && item.survivor === 'three' && item.filter));

  await navigate('session-handoff', {displayPlugins:'lease'});
  await evaluate("displayFixture.setShared(true)");
  await until("displayFixture.runtimeStatus === 'active'");
  await evaluate(`(()=>{
    const frame=document.createElement('iframe'); frame.id='fixture-window-b'; frame.src=location.href; document.body.append(frame);
    window.windowB=()=>frame.contentWindow?.displayFixture; return true;
  })()`);
  await until("windowB()?.runtimeStatus==='active'");
  await evaluate('windowB().closeSettings()');
  await until("windowB().error?.includes('Settings stream disconnected')");
  await evaluate('displayFixture.setShared(false)');
  await until("windowB().leases>=2 && windowB().runtimeStatus==='disabled' && displayFixture.runtimeStatus==='disabled' && !windowB().error");
  const leases = await evaluate(`[displayFixture,windowB()].map(f=>({leases:f.leases,reads:f.reads,state:f.runtimeStatus,error:f.error}))`);
  await evaluate('windowB().closeSettings()');
  await until("windowB().error?.includes('Settings stream disconnected')");
  await evaluate('displayFixture.setShared(true); windowB().refresh()');
  await until("windowB().leases>=3 && windowB().runtimeStatus==='active' && displayFixture.runtimeStatus==='active' && !windowB().error");
  const refreshed = await evaluate(`[displayFixture,windowB()].map(f=>({leases:f.leases,reads:f.reads,state:f.runtimeStatus,error:f.error}))`);
  await record('display-settings-leases',{reconnect:leases,refresh:refreshed},leases[1].reads>=2 && refreshed[1].reads>leases[1].reads && refreshed[0].leases===1);
  await evaluate("document.getElementById('fixture-window-b').remove()");

  await navigate('session-handoff', {displayPlugins:'registration'});
  await click(settingsButton);
  await until(`[...document.querySelectorAll('.settings-nav-item')].some(button => button.textContent.trim() === 'Plugins')`);
  await evaluate(`[...document.querySelectorAll('.settings-nav-item')].find(button => button.textContent.trim() === 'Plugins').click()`);
  const row = key => `[id="setting-plugin-plugin://mount.${key}@skill"]`;
  const toggle = key => row(key) + ' input[role="switch"]';
  await until(`document.querySelector('${toggle('b')}')?.checked`);
  const marketRows = [];
  for (const mode of ['registered','legacy','duplicates']) {
    await evaluate(`displayFixture.marketIdentity='${mode}'`);
    await click('#setting-plugin-marketplace');
    await until(`[...document.querySelectorAll('.plugin-market button')].some(b=>b.textContent==='Manage' && !b.disabled)`);
    await evaluate(`[...document.querySelectorAll('.plugin-market button')].find(b=>b.textContent==='Manage').click()`);
    await until(`document.querySelector('.plugin-manager__nav button:first-child')?.getAttribute('aria-pressed')==='true'`);
    if (mode === 'registered') await until(`document.querySelector('${row('b')} .plugin-manager__summary')?.getAttribute('aria-expanded')==='true'`);
    marketRows.push(await evaluate(`({mode:'${mode}',chosen:document.querySelector('.plugin-manager__summary[aria-expanded="true"]')?.querySelector('strong').textContent ?? null,
      identifiers:[...document.querySelectorAll('.plugin-manager__summary')].map(b=>b.innerText).filter(text=>text.includes('mount:')).length})`));
  }
  await record('plugin-market-registration',marketRows, marketRows[0].chosen==='Mount B' && marketRows[1].chosen===null && marketRows[2].chosen===null && marketRows.every(row=>row.identifiers===2));
  await click(toggle('b'));
  await until(`document.querySelector('${toggle('a')}')?.checked && document.querySelector('${toggle('b')}')?.checked === false`);
  await click(toggle('b'));
  await until(`document.querySelector('${toggle('b')}')?.checked`);
  await click(row('b') + ' .plugin-manager__summary');
  await click(row('b') + ' .plugin-manager__detail .settings-actions button');
  await until(`document.querySelector('.ws-open-dialog__footer-actions button:last-child:enabled')`);
  await click('.ws-open-dialog__footer-actions button:last-child');
  await until(`document.querySelector('.plugin-import .settings-actions button:last-child')`);
  await click('.plugin-import .settings-actions button:last-child');
  await until(`!document.querySelector('.plugin-import')`);
  const remove = row('b') + ' .plugin-manager__detail .settings-actions button[data-variant=danger-ghost]';
  const dialog = 'dialog[open] .achbit-gui-text-dialog footer';
  await evaluate(`document.querySelector('${remove}').focus()`);
  await key('Enter');
  await until(`document.activeElement===document.querySelector('${dialog} button:first-child')`);
  await key('Escape');
  await until(`!document.querySelector('${dialog}') && document.activeElement===document.querySelector('${remove}')`);
  const cancelled = await evaluate("!displayFixture.management.some(item=>item.action==='remove')");
  await record('plugin-removal-cancel', {cancelled}, cancelled);
  await click(remove);
  await until(`document.querySelector('${dialog} button[data-variant=danger]')`);
  await click(dialog + ' button[data-variant=danger]');
  await until(`!document.querySelector('${row('b')}') && document.querySelector('${toggle('a')}')?.checked`);
  const legacy = '[id="setting-plugin-ui:/fixture/theme"] input[role="switch"]';
  await click(legacy);
  await until(`document.querySelector('${legacy}')?.checked === false`);
  const management = await evaluate('displayFixture.management');
  const expected = ['disable','enable','update','remove'].map(action => ({
    action, target:'guidance:mount:b/team', ...(action === 'update' ? {path:'/fixture/new-skill/SKILL.md'} : {}),
  }));
  expected.push({action:'disable',target:'/fixture/theme'});
  await record('plugin-registration-management', {management,otherMountEnabled:true}, JSON.stringify(management)===JSON.stringify(expected));
}
