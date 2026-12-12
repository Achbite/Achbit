import assert from 'node:assert/strict';

// TCR in T-071-Architecture_Review-20261212/implementation/notice.md.
export async function checkPluginTip({ navigate, evaluate, cmd, until, frame, click, key, type, record }) {
  const tip = '.plugin-tip', gear = '[data-ui-action="navigation.sidebar.settings"]';
  const dismiss = '[data-ui-action="navigation.plugin-tip.dismiss"]', manage = '[data-ui-action="navigation.plugin-tip.manage"]';
  const input = '[data-ui-action="composer.controls.input"]', page = '.settings-nav-item[aria-current=page]';
  const q = s => 'document.querySelector(' + JSON.stringify(s) + ')';
  const size = (width, height) => cmd('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false });
  const start = async language => {
    await navigate('send-echo', { scene: 'new', language, 'plugin-tip': 1 });
    await until(q(input));
    assert.equal(await evaluate('!!' + q(tip)), false);
  };
  const show = async (hidden = false) => {
    if (hidden) await evaluate("Object.defineProperty(document, 'visibilityState', { configurable: true, value: 'hidden' }); true");
    await evaluate('window.echoFixture.settingsReady()');
    if (hidden) {
      await frame();
      assert.equal(await evaluate('!!' + q(tip)), false);
      await evaluate("delete document.visibilityState; document.dispatchEvent(new Event('visibilitychange'))");
    }
    await until(q(tip));
    await until(q(tip) + '.getAnimations().length === 0');
    await frame();
  };
  const inspect = async (name, copy) => {
    const view = await evaluate(`(() => {
      const t = ${q(tip)}, rect = t.getBoundingClientRect(), editor = ${q(input)}.getBoundingClientRect();
      const clear = rect.right <= editor.left || rect.bottom <= editor.top;
      const reachable = [${q(gear)}, ${q(dismiss)}, ${q(manage)}].every(button => {
        const b = button.getBoundingClientRect();
        return button.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2));
      });
      return { text: t.innerText, clear, reachable, bounds: rect.toJSON(),
        fits: rect.left >= 0 && rect.top >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight && t.scrollWidth <= t.clientWidth };
    })()`);
    await record(name, view, view.fits && view.clear && view.reachable && view.text.includes(copy));
  };
  const unchanged = async () => assert.equal(await evaluate('window.echoFixture.disabledPlugins()'), '[]');
  await size(1280, 800);
  await start('zh-CN');
  await evaluate('localStorage.clear()');
  await show(true);
  await inspect('plugin-tip-zh', '内置插件默认全部启用');
  await click(manage);
  await until("document.querySelectorAll('.plugin-manager__summary').length >= 7");
  const names = await evaluate("[...document.querySelectorAll('.plugin-manager__summary strong')].map(el => el.innerText)");
  await record('plugin-tip-settings-zh', names, ['前端设计', '后端设计', '代码简化', '技能创建'].every(item => names.includes(item))
    && await evaluate(q(page) + '.innerText.trim()') === '插件');
  await unchanged();
  await key('Escape');
  await until('!' + q(page));
  assert.equal(await evaluate('!!' + q(tip)), false);
  await click(gear);
  await until(q(page) + '?.innerText.trim() === "通用"');
  await key('Escape');
  await start('en-US');
  await evaluate('window.echoFixture.settingsReady()');
  await frame();
  assert.equal(await evaluate('!!' + q(tip)), false, 'returning in another language must not repeat the tip');

  await size(470, 750);
  await cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });
  await start('en-US');
  await evaluate("localStorage.clear(); document.documentElement.dataset.theme='dark'; document.documentElement.dataset.accent='blue'");
  await type(input, 'Keep this draft');
  await show();
  assert.equal(await evaluate('document.activeElement === ' + q(input)), true);
  await inspect('plugin-tip-en-narrow', 'All built-in plugins are on by default');
  await size(1220, 800);
  await until(q('.achbit-gui-workbench') + '.getAnimations().length === 0');
  await inspect('plugin-tip-en', 'All built-in plugins are on by default');
  await size(470, 750);
  await frame();
  await evaluate(q(gear) + '.focus()');
  await key('Tab');
  assert.equal(await evaluate('document.activeElement === ' + q(dismiss)), true);
  await key('Tab');
  assert.equal(await evaluate('document.activeElement === ' + q(manage)), true);
  await key('Enter');
  await until(q(page) + '?.innerText.trim() === "Plugins"');
  await size(1220, 800);
  await until("document.querySelectorAll('.plugin-manager__summary').length >= 7");
  await frame();
  const english = await evaluate("[...document.querySelectorAll('.plugin-manager__summary strong')].map(el => el.innerText)");
  await record('plugin-tip-settings-en', english, ['Frontend Design', 'Backend Design', 'Code Simplification', 'Skill Creator'].every(name => english.includes(name)));
  await key('Escape');
  await until('document.activeElement === ' + q(gear));
  assert.equal(await evaluate(q(input) + '.value'), 'Keep this draft');
  await record('plugin-tip-return', { focused: await evaluate('document.activeElement.dataset.uiAction'), draft: await evaluate(q(input) + '.value') },
    !await evaluate('!!' + q(tip)));
  await unchanged();

  for (const action of ['escape', 'close', 'outside']) {
    await start('zh-CN');
    await evaluate('localStorage.clear()');
    await show();
    if (action === 'escape') {
      await evaluate(q(dismiss) + '.focus()');
      await key('Escape');
      assert.equal(await evaluate('document.activeElement === ' + q(gear)), true);
    } else await click(action === 'close' ? dismiss : input);
    assert.equal(await evaluate('!!' + q(tip)), false);
    await unchanged();
    await start('zh-CN');
    await evaluate('window.echoFixture.settingsReady()');
    await frame();
    assert.equal(await evaluate('!!' + q(tip)), false, action);
  }
}
