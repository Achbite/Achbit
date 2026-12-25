import assert from 'node:assert/strict';

export async function checkReadingRail({navigate,cmd,evaluate,until,click,frame,record}) {
  const nav='.achbit-gui-session-main .conversation-navigation';
  const reader='[data-ui-action="reader.controls.toggle"]';
  const visible=selector=>'!!document.querySelector('+JSON.stringify(selector)+')?.checkVisibility({visibilityProperty:true})';
  const show=kind=>evaluate('window.echoFixture.readingContent('+JSON.stringify(kind)+')');
  const expect=flag=>until((flag?'':'!')+'('+visible(nav)+')');
  const resize=width=>cmd('Emulation.setDeviceMetricsOverride',{width,height:880,deviceScaleFactor:1,mobile:false});
  await resize(1440);
  await navigate('send-echo',{scene:'reading-rail'});
  await expect(true);
  await until(visible('.achbit-gui-output-card'));
  await click(nav+' button:nth-of-type(8)');
  const scrollTop=()=>evaluate("document.querySelector('.local-agent__body').scrollTop");
  const body=await scrollTop();
  assert.ok(body>0,'the test starts from a detached reading position');
  for (const kind of ['task','output']) {
    await show(kind);
    await until(visible('.achbit-gui-'+kind+'-item'));
    await frame();
    assert.equal(await evaluate(visible(nav)),true,kind+' must leave message navigation available');
    assert.equal(await scrollTop(),body,kind+' must preserve the reading position');
  }
  assert.equal(await evaluate(visible('[data-ui-action="navigation.sidebar.settings"]')),true);
  await click(nav+' button:first-of-type');
  await until("document.querySelector('.local-agent__body').scrollTop < "+body);
  await resize(1000); await expect(true);
  await resize(1121); await expect(true);
  await resize(1440); await expect(true);
  await show('empty'); await expect(true);
  await click(reader); await until(visible('.local-agent__reader')); await expect(false);
  await click(reader); await expect(true);
  await show('project');
  await until(visible('.project-rail-expanded .project-bus-heading')); await expect(false);
  const chat = '.achbit-gui-session-main';
  const marker = 'window.echoFixture.readMarker()';
  await evaluate("window.echoFixture.finishRun('run:wide')");
  await until(marker + " === 'run:wide:completed'");
  await resize(1120); await until('!' + visible(chat));
  await evaluate("window.echoFixture.finishRun('run:covered')"); await frame();
  assert.equal(await evaluate(marker), 'run:wide:completed', 'a full-width project covers the conversation');
  await click('.project-rail-heading .project-return-arrow');
  await until(visible('#project-work-open')); await expect(true);
  await until(marker + " === 'run:covered:completed'");
  await click('#project-work-open');
  await until(visible('.project-bus-heading')); await expect(false);
  await until('!' + visible(chat));
  await evaluate("window.echoFixture.finishRun('run:resized')"); await frame();
  assert.equal(await evaluate(marker), 'run:covered:completed');
  await resize(1121); await until(visible(chat));
  await until(marker + " === 'run:resized:completed'");
  await resize(1440);
  await click('.project-bus-heading'); await expect(false);
  await resize(1000); await expect(false);
  await show('empty'); await expect(true);
  await resize(1440);
  await click('[data-ui-action="navigation.sidebar.settings"]'); await expect(false);
  await click('[data-ui-action="navigation.toolbar.back"]'); await expect(true);
  await frame();
  await record('message-navigation-reading-occupancy',{ordinary:'visible',wideTaskOrOutput:'visible',stackedCard:'visible',
    collaboration:'hidden',splitReader:'hidden',afterClose:'visible'},true);
}
