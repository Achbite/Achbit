// TCR: .task-artifacts/T-069-GUI_Design_Audit-20261210/plugin-architecture/三层复审-20261211/release-stabilization/GUI-TCR.md
export async function checkReviewStabilization({ navigate, evaluate, until, click, frame, record }) {
  const path = '/fixture/lifecycle-composer', theme = '/fixture/lifecycle-theme';
  const status = id => `displayFixture.statuses[${JSON.stringify(id)}]`;
  const events = name => `displayFixture.events.filter(e=>e===${JSON.stringify(name)}).length`;
  const enable = (a,b,hold=false) => evaluate(`displayFixture.lifecycle(${a},${b},${hold})`);
  const start = async () => {
    await navigate('session-handoff',{displayPlugins:'lifecycle'});
    await until("document.querySelector('[data-ui-plugin=\"achbit.regions\"] .achbit-gui-titlebar')");
  };
  await start();
  await evaluate(`new Promise(resolve=>{
    const frame=document.createElement('iframe');frame.srcdoc='<input aria-label="draft">';
    const title=document.querySelector('.achbit-gui-titlebar');
    frame.addEventListener('load',()=>{const doc=frame.contentDocument;doc.querySelector('input').value='kept draft';window.readPluginFrame=()=>({
      sameTitle:title===document.querySelector('.achbit-gui-titlebar'),sameFrame:title.contains(frame),
      sameDocument:doc===frame.contentDocument,draft:frame.contentDocument?.querySelector('input')?.value});resolve(true)},{once:true});
    title.append(frame);
  })`);
  await enable(true,true);
  await until(`${status(path)}==='active' && ${events('composer.mount')}>0`);
  await until(`${status('builtin:regions')}==='active'`);await frame();
  const enabled=await evaluate('readPluginFrame()');
  await enable(true,false);await until(`!${status(path)} && ${events('composer.dispose')}>0`);
  await until(`${status('builtin:regions')}==='active'`);await frame();
  const disabled=await evaluate('readPluginFrame()');
  await record('plugin-unrelated-live-frame',{enabled,disabled},[enabled,disabled].every(v=>v.sameTitle&&v.sameFrame&&v.sameDocument&&v.draft==='kept draft'));

  await enable(true,true);await until(`${status(path)}==='active'`);await frame();
  await evaluate(`displayFixture.failDisposal=true;displayFixture.refresh(${JSON.stringify(path)})`);
  const fault='[data-ui-owner="region.composer.actions"][role="alert"]';
  await until(`document.querySelector('${fault}')?.textContent.includes('retiring composer failed')`);
  const mounts=await evaluate(events('composer.mount')), appliedBeforeRetry=await evaluate(events('composer.apply'));
  await click(fault+' button');
  await until(`${events('composer.apply')}>${appliedBeforeRetry} && ${status(path)}!=='loading'`);await frame();
  const recovered=await evaluate(`({status:${status(path)},mounts:${events('composer.mount')},error:document.querySelector('${fault}')?.textContent})`);
  await record('plugin-dispose-retry',{oldError:'retiring composer failed',mounts,recovered},recovered.status==='active'&&recovered.mounts===mounts+1&&!recovered.error);

  await start();await enable(true,true);await until(`${status(path)}==='active' && ${status(theme)}==='active'`);
  const applied=await evaluate(events('theme.apply'));
  await enable(false,true,true);await until(`!${status(theme)}`);
  const prior=await evaluate(events('composer.apply'));
  await evaluate(`displayFixture.refresh(${JSON.stringify(path)})`);await until(`${events('composer.apply')}>${prior} && ${status(path)}==='active'`);await frame();
  const during=await evaluate(`({theme:${status(theme)},themeApplications:${events('theme.apply')},composer:${status(path)}})`);
  await evaluate('displayFixture.releaseFiles()');await until(`!${status(theme)}`);
  await enable(true,true);await until(`${status(theme)}==='active'`);
  const reenabled=await evaluate(events('theme.apply'));
  await record('plugin-retry-selected-sources',{applied,during,reenabled},during.theme===undefined&&during.themeApplications===applied&&during.composer==='active'&&reenabled===applied+1);

  await navigate('send-echo',{scene:'reading-rail','member-reading':'1','member-live':'1','member-pages':'1'});
  await evaluate('echoFixture.readingContent("project")');
  await until('document.querySelector("#project-work-open")');
  await click('#project-work-open');
  const member='.project-session-members [data-history-member="helper"]';await until(`document.querySelector('${member}')`);await click(member);
  const attempt='.project-member-history .member-flow-attempt[data-attempt-id="A"]';
  const activity='[data-source-item="paged-199"]';
  await until(`document.querySelector('${attempt}') && document.querySelector('${activity}')`);
  const buttons=()=>evaluate(`[...document.querySelectorAll('${attempt} > button')].map(e=>e.textContent)`);
  const earlier=async label=>{await until(`[...document.querySelectorAll('${attempt} > button')].some(e=>e.textContent===${JSON.stringify(label)}&&!e.disabled)`);
    await evaluate(`[...document.querySelectorAll('${attempt} > button')].find(e=>e.textContent===${JSON.stringify(label)}).click()`);
    await until(`![...document.querySelectorAll('${attempt} > button')].some(e=>e.textContent===${JSON.stringify(label)})`);};
  const labels=await buttons();await earlier(labels[0]);await earlier(labels[1]);
  const more='[data-member-history-earlier]';
  for(let i=0;i<30 && await evaluate(`!!document.querySelector('${more}')`);i++) await click(more);
  const rows=()=>evaluate(`(()=>{const ids=prefix=>Array.from(document.querySelectorAll('.project-member-history [data-source-item^="'+prefix+'"]'),e=>Number(e.dataset.sourceItem.slice(prefix.length))).sort((a,b)=>a-b);return{activity:ids('paged-'),mail:ids('letter-'),updated:document.querySelector('${activity}')?.textContent}})()`);
  const initial=await rows();await evaluate('echoFixture.advanceMember()');await until(`document.querySelector('[data-source-item="paged-201"]')`);
  for(let i=0;i<30 && await evaluate(`!!document.querySelector('${more}')`);i++) await click(more);
  const current=await rows(), sequence=n=>Array.from({length:n},(_,i)=>i+1).join();
  await record('member-attempt-live-pagination',{labels,initial,current},initial.activity.join()===sequence(200)&&initial.mail.join()===sequence(200)&&current.activity.join()===sequence(201)&&current.mail.join()===sequence(201)&&current.updated.includes('r1'));
}
