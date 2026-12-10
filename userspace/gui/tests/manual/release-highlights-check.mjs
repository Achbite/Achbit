import assert from 'node:assert/strict';

export async function checkReleaseHighlights({ navigate, evaluate, cmd, click, key, until, record }) {
  // Only the native receipt and window visibility are simulated. Startup, storage, UI and notes are the product.
  const init = await cmd('Page.addScriptToEvaluateOnNewDocument', { source: `
    const mode = new URL(location.href).searchParams.get('release');
    if (mode) {
      let visibility = mode === 'hidden' ? 'hidden' : 'visible';
      Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => visibility });
      window.showReleaseWindow = () => { visibility = 'visible'; document.dispatchEvent(new Event('visibilitychange')); };
      window.releaseClaims = 0;
      window.__TAURI__ = { core: { invoke: async command => {
        if (command === 'achbit_update_restore') {
          return mode === 'fresh' || sessionStorage.getItem('releaseAlreadyClaimed') ? null : { 'achbit:composer:release-test': 'saved draft' };
        }
        if (command === 'achbit_update_restored') {
          window.releaseClaims++;
          if (mode === 'retry' && window.releaseClaims === 1) throw Error('Could not consume update receipt');
          if (mode === 'hidden') sessionStorage.setItem('releaseAlreadyClaimed', 'yes');
          return mode === 'silent' ? null : mode === 'stale' ? '0.8.0' : '0.8.1';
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
  } finally {
    await cmd('Page.removeScriptToEvaluateOnNewDocument', { identifier: init.identifier });
  }
}
