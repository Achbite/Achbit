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
  const body=await evaluate("document.querySelector('.local-agent__body').scrollTop");
  assert.ok(body>0,'the test starts from a detached reading position');
  await show('task'); await expect(false);
  assert.equal(await evaluate("document.querySelector('.local-agent__body').scrollTop"),body);
  assert.equal(await evaluate(visible('[data-ui-action="navigation.sidebar.settings"]')),true);
  await show('output'); await until(visible('.achbit-gui-output-item')); await expect(false);
  await resize(1000); await expect(true);
  await resize(1440); await expect(false);
  await show('empty'); await expect(true);
  await click(reader); await until(visible('.local-agent__reader')); await expect(false);
  await click(reader); await expect(true);
  await show('project');
  await until(visible('.project-bus-heading')); await expect(false);
  await click('.project-bus-heading'); await expect(false);
  await resize(1000); await expect(false);
  await show('empty'); await expect(true);
  await resize(1440);
  await click('[data-ui-action="navigation.sidebar.settings"]'); await expect(false);
  await click('[data-ui-action="navigation.toolbar.back"]'); await expect(true);
  await frame();
  await record('message-navigation-reading-occupancy',{ordinary:'visible',wideTaskOrOutput:'hidden',stackedCard:'visible',
    collaboration:'hidden',splitReader:'hidden',afterClose:'visible'},true);
}
