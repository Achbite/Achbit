import assert from 'node:assert/strict';

export async function checkReleaseHighlights({ navigate, evaluate, cmd, click, key, until, record }) {
  // Only the native receipt and window visibility are simulated. Startup, storage, UI and notes are the product.
  const init = await cmd('Page.addScriptToEvaluateOnNewDocument', { source: `
    const query = new URL(location.href).searchParams;
    const mode = query.get('release');
    const currentVersion = query.get('installed') || '0.8.1';
    if (mode) {
      let visibility = mode === 'hidden' ? 'hidden' : 'visible';
      Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => visibility });
      window.showReleaseWindow = () => { visibility = 'visible'; document.dispatchEvent(new Event('visibilitychange')); };
      window.releaseClaims = 0;
      window.__TAURI__ = { event: { listen: async () => () => {} }, core: { invoke: async command => {
        if (command === 'achbit_update_status') return { currentVersion, phase: mode === 'failed' ? 'error' : 'updated',
          version: mode === 'rollback' ? '0.8.4' : currentVersion, error: mode === 'failed' ? 'Install failed' : null };
        if (command === 'achbit_update_restore') {
          return mode === 'fresh' || sessionStorage.getItem('releaseAlreadyClaimed') ? null : { 'achbit:composer:release-test': 'saved draft' };
        }
        if (command === 'achbit_update_restored') {
          window.releaseClaims++;
          if (mode === 'retry' && window.releaseClaims === 1) throw Error('Could not consume update receipt');
          if (mode === 'hidden') sessionStorage.setItem('releaseAlreadyClaimed', 'yes');
          if (mode === 'legacy') return currentVersion;
          if (mode === 'stale') return '0.8.0';
          if (['silent', 'failed', 'rollback'].includes(mode)) return null;
          return '0.8.1';
        }
        return null;
      } } };
    }` });
  try {
    for (const mode of ['fresh', 'silent', 'stale', 'retry', 'hidden', 'reopen']) {
      await navigate('status-reminders', { release: mode });
      await until("document.querySelector('[data-release-mounted]')");
      if (mode === 'retry') {
        await until("document.querySelector('.release-notice [role=alert]')");
        await click('.release-notice > button');
        await until("document.querySelector('.release-notice__link')");
        assert.equal(await evaluate('window.releaseClaims'), 2);
      } else if (mode === 'hidden') {
        assert.equal(await evaluate('window.releaseClaims'), 0);
        assert.equal(await evaluate("sessionStorage.getItem('achbit:composer:release-test')"), 'saved draft');
        assert.equal(await evaluate("Boolean(document.querySelector('.release-notice'))"), false);
        await evaluate('window.showReleaseWindow()');
        await until("document.querySelector('.release-notice__link')");
        await record('release-highlights-first-visible', await evaluate("document.querySelector('.release-notice').innerText"), await evaluate('window.releaseClaims === 1'));
        await click('.release-notice__link');
        await until("document.querySelector('.release-notes-page section')?.innerText.includes('Codex')");
        await key('Escape');
        assert.equal(await evaluate("Boolean(document.querySelector('.release-notice__link')) && !document.querySelector('dialog[open]')"), true);
        await click('.release-notice header button');
        assert.equal(await evaluate("Boolean(document.querySelector('.release-notice'))"), false);
      } else {
        assert.equal(await evaluate('window.releaseClaims'), mode === 'fresh' || mode === 'reopen' ? 0 : 1, mode);
        assert.equal(await evaluate("Boolean(document.querySelector('.release-notice'))"), false, mode);
      }
    }
    await click('[data-release-mounted] button');
    await until("document.querySelector('.release-notes-page section')?.innerText.includes('Codex')");
    await record('release-highlights-notes-reopened', await evaluate("document.querySelector('.release-notes-page h2').innerText"), true);

    const receipt = "localStorage.getItem('achbit.ui.pluginTipSeen')";
    const outputs = [];
    for (const [release, installed, expected, announcement = false] of [
      ['fresh', '0.8.4', '1'], ['silent', '0.8.3', '1'], ['legacy', '0.8.3', '1'],
      ['silent', '0.8.4', 'expired'], ['noSidebar', '0.8.4', 'expired'], ['reopen', '0.8.4', 'expired'],
      ['failed', '0.8.3', null], ['rollback', '0.8.3', null], ['hidden', '0.8.1', 'expired', true],
    ]) {
      if (release !== 'reopen') {
        await evaluate("sessionStorage.removeItem('releaseAlreadyClaimed'); localStorage.removeItem('achbit.ui.pluginTipSeen')");
      } else await evaluate("sessionStorage.setItem('releaseAlreadyClaimed', 'yes')");
      await navigate('status-reminders', release === 'noSidebar' ? { release: 'silent', installed } : { release, installed, onboarding: 1 });
      await until("document.querySelector('[data-release-mounted]')");
      if (release === 'hidden') {
        assert.equal(await evaluate(receipt), null);
        await evaluate('window.showReleaseWindow()');
      }
      if (!['fresh', 'reopen'].includes(release)) await until('window.releaseClaims === 1');
      if (expected) await until(receipt + ' === ' + JSON.stringify(expected));
      const visible = await evaluate("!!document.querySelector('.plugin-tip')");
      assert.equal(visible, expected === '1', release);
      assert.equal(await evaluate(receipt), expected, release);
      assert.equal(await evaluate("!!document.querySelector('.release-notice')"), announcement, release);
      outputs.push({ release, installed, visible, announcement });
    }
    await record('version-specific-onboarding', outputs, true);

    await evaluate("sessionStorage.removeItem('releaseAlreadyClaimed'); localStorage.removeItem('achbit.ui.pluginTipSeen')");
    for (const [locale, heading, other] of [
      ['zh-CN', '插件与技能', 'Plugins and Skills'], ['en-US', 'Plugins and Skills', '插件与技能'],
    ]) {
      await navigate('status-reminders', { release: 'silent', installed: '0.8.3', ...(locale === 'en-US' && { english: 1 }) });
      await until("window.releaseClaims === 1 && document.querySelector('[data-release-mounted] button')");
      assert.equal(await evaluate("!!document.querySelector('.release-notice')"), false);
      await click('[data-release-mounted] button');
      await until("document.querySelector('.release-notes-page section')?.innerText.includes(" + JSON.stringify(heading) + ")");
      const text = await evaluate("document.querySelector('.release-notes-page').innerText");
      assert.ok(text.includes('0.8.3') && !text.includes(other));
      await record('quiet-release-notes-' + locale, text, true);
      await key('Escape');
    }
  } finally {
    await cmd('Page.removeScriptToEvaluateOnNewDocument', { identifier: init.identifier });
  }
}
