// The package design-test command builds and serves the fixtures in the development container.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { spawn } from 'node:child_process';
import { readFile, writeFile, mkdir, mkdtemp, rm } from 'node:fs/promises';
import { resolve, join, extname, relative, isAbsolute, sep } from 'node:path';
import { tmpdir } from 'node:os';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import { checkScrollbars } from './scrollbar-check.mjs';
import { checkWorkbenchScrollbarOwners } from './scrollbar-separator-check.mjs';
import { checkNavigationRail, checkSidebarMode } from './navigation-rail-check.mjs';
import { checkTextReview } from './text-review-check.mjs';
import { checkReadingRail } from './reading-rail-check.mjs';
import { checkFilePaths } from './file-paths-check.mjs';
import { checkWorkbenchEdges } from './workbench-edges-check.mjs';
import { checkComposerAccessories, checkSettingsFill } from './composer-accessories-check.mjs';
import { checkCollaborationEditors } from './collaboration-editor-check.mjs';
import { checkReaderLocationAndSize } from './reader-location-adaptive-check.mjs';
import { checkReviewStabilization } from './review-stabilization-check.mjs';
import { checkPaneMotion } from './pane-motion-check.mjs';
import { checkReaderTreeReplay } from './reader-tree-check.mjs';
import { checkChangeReview, checkDiffLayout } from './diff-layout-check.mjs';
import { checkReaderFileMenu, checkReaderSplit } from './reader-split-check.mjs';
import { checkComposerOverlays } from './composer-overlay-check.mjs';
import { checkViewportFollow } from './viewport-follow-check.mjs';
import { checkSendEcho } from './send-echo-check.mjs';
import { checkComposerPluginMentions } from './composer-plugin-mentions-check.mjs';
import { checkProjectQuestions } from './project-questions-check.mjs';
import { checkMemberRichScale } from './member-rich-scale-check.mjs';
import { checkAnsweredMemberReading } from './answered-member-reading-check.mjs';
import { checkQuestionReplySizing } from './question-reply-sizing-check.mjs';
import { checkApprovalMessages } from './approval-message-check.mjs';
import { checkPreviewDesign } from './preview-design-check.mjs';
import { checkPreviewLayout } from './preview-layout-check.mjs';
import { checkLiveWindows } from './live-windows-check.mjs';
import { checkArtifactOpening } from './artifact-opening-check.mjs';
import { checkLongText } from './long-text-check.mjs';
import { checkRichFormatBoundaries } from './rich-format-boundary-check.mjs';
import { checkFileAttachmentCards } from './file-attachment-cards-check.mjs';
import { checkAttachmentThumbnails } from './attachment-thumbnails-check.mjs';
import { checkDisplayPlugins } from './display-plugin-check.mjs';
import { checkGitHubAccount } from './github-account-check.mjs';
import { checkPluginMarketplace } from './plugin-marketplace-check.mjs';
import { checkSettingsPages, checkCompletionWindow } from './settings-system-check.mjs';
import { checkReleaseHighlights } from './release-highlights-check.mjs';
import { checkPluginTip } from './plugin-tip-check.mjs';
import { checkCompletionSeal } from './completion-seal-check.mjs';
import { checkUnappliedReminders } from './unapplied-reminders-check.mjs';
import { checkFlatCompletion } from './completion-flat-check.mjs';
const preview = resolve(process.env.UI_FIXTURE_ROOT ?? fileURLToPath(new URL('../../../../.task-artifacts/manual-preview', import.meta.url)));
const product = process.env.UI_PRODUCT_ROOT ? resolve(process.env.UI_PRODUCT_ROOT) : preview;
const out = process.env.UI_EVIDENCE_DIR ? resolve(process.env.UI_EVIDENCE_DIR) : await mkdtemp(join(tmpdir(), 'achbit-ui-results-'));
console.log('Browser evidence: ' + out);
await mkdir(out, { recursive: true });
const mime = { '.html': 'text/html', '.js': 'application/javascript', '.mjs': 'application/javascript', '.wasm': 'application/wasm', '.css': 'text/css', '.woff2': 'font/woff2', '.svg': 'image/svg+xml' };
const server = createServer(async (req, res) => {
  try {
    const pathname = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
    const standalone = pathname.startsWith('/built-reminder/');
    const root = standalone ? product : preview;
    const path = resolve(root, '.' + (standalone ? pathname.slice('/built-reminder'.length) : pathname.replace(/^\/tests\/manual\/pdfjs\//u, '/pdfjs/')));
    const child = relative(root, path);
    assert.ok(child && !isAbsolute(child) && child !== '..' && !child.startsWith('..' + sep));
    const data = await readFile(path); res.writeHead(200, { 'content-type': mime[extname(path)] ?? 'application/octet-stream' }); res.end(data);
  } catch (error) { res.writeHead(404); res.end(String(error)); }
});
await new Promise(done => server.listen(0, '127.0.0.1', done));
const base = `http://127.0.0.1:${server.address().port}`, profile = await mkdtemp(join(tmpdir(), 'achbit-interactions-'));
let browser, ws, id = 0;
const pending = new Map(), listeners = new Map(), results = [];
try {
  // Chromium needs --no-sandbox for the root-owned Linux container, not the Windows host.
  const containerFlags = process.platform === 'linux' && process.getuid() === 0 ? ['--no-sandbox', '--disable-dev-shm-usage'] : [];
  browser = spawn(process.env.CHROMIUM_BIN || 'chromium', ['--headless=new', ...containerFlags, '--remote-debugging-port=0', '--user-data-dir=' + profile, 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
  let logs = '';
  const endpoint = await new Promise((done, reject) => {
    browser.stderr.on('data', data => { logs += data; const match = /DevTools listening on (ws:\/\/[^\s]+)/.exec(logs); if (match) done(match[1]); });
    browser.once('error', reject); browser.once('exit', code => reject(Error('Browser exited ' + code)));
  });
  ws = new WebSocket(endpoint); await once(ws, 'open');
  ws.addEventListener('message', event => {
    const value = JSON.parse(event.data);
    if (value.id) {
      const task = pending.get(value.id);
      if (task) { pending.delete(value.id); clearTimeout(task.timer); value.error ? task.reject(Error(JSON.stringify(value.error))) : task.resolve(value.result); }
    } else listeners.get(value.sessionId + ':' + value.method)?.(value.params);
  });
  const call = (method, params = {}, sessionId, timeout = 20_000) => new Promise((resolve, reject) => {
    const requestId = ++id, timer = setTimeout(() => { pending.delete(requestId); reject(Error(method + ' deadline')); }, timeout);
    pending.set(requestId, { resolve, reject, timer }); ws.send(JSON.stringify({ id: requestId, method, params, sessionId }));
  });
  const { targetId } = await call('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await call('Target.attachToTarget', { targetId, flatten: true });
  const cmd = (method, params, timeout) => call(method, params, sessionId, timeout);
  await cmd('Page.enable'); await cmd('Runtime.enable');
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
  const evaluate = async (expression, timeout) => {
    const value = await cmd('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }, timeout);
    if (value.exceptionDetails) throw Error(value.exceptionDetails.exception?.description ?? value.exceptionDetails.text);
    return value.result.value;
  };
  const frame = () => evaluate('new Promise(done=>requestAnimationFrame(()=>requestAnimationFrame(done)))');
  const until = condition => evaluate(`new Promise((done,reject)=>{const end=performance.now()+8000;const check=()=>{if(${condition})done();else if(performance.now()>end)reject(Error('condition timeout: '+${JSON.stringify(condition)}));else setTimeout(check,25)};check()})`);
  const navigateEntry = async (path, query = {}) => {
    let timer;
    const loaded = new Promise((done, reject) => { timer = setTimeout(() => reject(Error('load timeout')), 20000); listeners.set(sessionId + ':Page.loadEventFired', () => { clearTimeout(timer); done(); }); });
    await cmd('Page.navigate', { url: `${base}${path}?${new URLSearchParams(query)}` }); await loaded;
    await until('document.querySelector("#root")?.childElementCount>0'); await frame();
  };
  const navigate = (name, query) => navigateEntry(`/tests/manual/${name}.html`, query);
  const moveTo = async selector => {
    const point = await evaluate(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});if(!e)throw Error('missing element');e.scrollIntoView({block:'nearest'});const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
    await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', ...point });
    return point;
  };
  const click = async selector => {
    const point = await moveTo(selector);
    await cmd('Input.dispatchMouseEvent', { type: 'mousePressed', button: 'left', clickCount: 1, ...point });
    await cmd('Input.dispatchMouseEvent', { type: 'mouseReleased', button: 'left', clickCount: 1, ...point }); await frame();
  };
  const key = async (key, code = key, modifiers = 0) => {
    const keyCodes = { Tab: 9, Escape: 27, Enter: 13, a: 65, ' ': 32 };
    // Chromium uses the text event for native summary/button activation by Enter.
    const text = !modifiers && key === 'Enter' ? '\r' : !modifiers && key === ' ' ? ' ' : undefined;
    await cmd('Input.dispatchKeyEvent', { type: 'keyDown', key, code, modifiers, text, windowsVirtualKeyCode: keyCodes[key] ?? 0 });
    await cmd('Input.dispatchKeyEvent', { type: 'keyUp', key, code, modifiers }); await frame();
  };
  const selectAll = async () => {
    if (process.platform !== 'darwin') return key('a', 'KeyA', 2);
    // CDP bypasses AppKit's key bindings. Deliver the native editing command too.
    await cmd('Input.dispatchKeyEvent', { type: 'keyDown', key: 'a', code: 'KeyA', modifiers: 4, commands: ['selectAll'] });
    await cmd('Input.dispatchKeyEvent', { type: 'keyUp', key: 'a', code: 'KeyA' });
  };
  const type = async (selector, text) => { await click(selector); await selectAll(); await cmd('Input.insertText', { text }); await frame(); };
  const record = async (name, actual, pass) => {
    results.push({ name, actual, pass }); await writeFile(join(out, 'results.json'), JSON.stringify(results, null, 2));
    const image = await cmd('Page.captureScreenshot', { format: 'png' }); await writeFile(join(out, name + '.png'), Buffer.from(image.data, 'base64'));
    console.log(`${pass ? 'PASS' : 'FAIL'} ${name}: ${JSON.stringify(actual)}`);
  };
  // A sandboxed srcdoc can be an out-of-process iframe. Inspect that exact frame
  // from the isolated browser, without enabling same-origin or scripts in the product.
  const frameContent = async (selector, expression) => {
    const element = await cmd('Runtime.evaluate',{expression:`document.querySelector(${JSON.stringify(selector)})`});
    const { node } = await cmd('DOM.describeNode',{objectId:element.result.objectId});
    await cmd('Runtime.releaseObject',{objectId:element.result.objectId});
    const { targetInfos } = await call('Target.getTargets');
    let result;
    if (targetInfos.some(t => t.type==='iframe' && t.targetId===node.frameId)) {
      const sub = await call('Target.attachToTarget',{targetId:node.frameId,flatten:true});
      try { result=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true},sub.sessionId); }
      finally { await call('Target.detachFromTarget',{sessionId:sub.sessionId}); }
    } else {
      const world=await cmd('Page.createIsolatedWorld',{frameId:node.frameId,worldName:'document-observation'});
      result=await cmd('Runtime.evaluate',{contextId:world.executionContextId,expression,returnByValue:true,awaitPromise:true});
    }
    if (result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
    return result.result.value;
  };
  const onFileChooser = listener => {
    const event = sessionId + ':Page.fileChooserOpened';
    listeners.set(event, listener);
    return () => listeners.delete(event);
  };
  const controls = { navigate, evaluate, cmd, until, frame, frameContent, moveTo, click, key, selectAll, record, onFileChooser };
  async function checkReasoningSliderReopen() {
    const trigger = '.achbit-session-model__selector';
    for (const control of ['default', 'segments']) {
      await navigate('model-panel', control === 'default' ? {} : { control });
      await evaluate(`document.addEventListener('transitionstart', event => {
        if (event.target.matches('.achbit-session-model__menu') && event.propertyName === 'opacity')
          window.modelEntering = true;
      })`);
      await click(trigger);
      await until("getComputedStyle(document.querySelector('.achbit-session-model__menu')).opacity === '1'");
      const result = await evaluate(`({
        entered: window.modelEntering === true,
        range: !!document.querySelector('.achbit-reasoning-slider input[type=range]'),
        buttons: document.querySelectorAll('.achbit-session-model__efforts [role=radio]').length,
        checked: document.querySelectorAll('.achbit-session-model__efforts [aria-checked=true]').length,
        effort: window.__modelPanel.snapshot().effort, writes: window.__modelPanel.snapshot().writes.length
      })`);
      const valid = control === 'default' ? result.range && !result.buttons : !result.range && result.buttons === 3 && result.checked === 1;
      await record('reasoning-composer-' + control, result, result.entered && valid && result.effort === 'high' && result.writes === 0);
    }
    for (const effort of ['high', 'max']) {
      await navigate('model-panel', { control: 'slider' });
      await click(trigger);
      if (effort === 'max') {
        await evaluate(`(() => {
          window.sliderImpacts = 0;
          document.addEventListener('animationstart', event => {
            if (event.animationName === 'achbit-reasoning-splash') window.sliderImpacts++;
          });
          document.querySelector('.achbit-reasoning-slider input').focus();
        })()`);
        await key('End');
        await until('window.sliderImpacts === 1');
      }
      await until(`window.__modelPanel.snapshot().effort === '${effort}'`);
      const layer = effort === 'max' ? '[data-energized]' : '[data-flowing]';
      const rates = `document.querySelector('.achbit-reasoning-slider${layer}')?.getAnimations({subtree:true}).map(animation => animation.playbackRate)`;
      await click('.achbit-session-model__subagents');
      await until(`${rates}?.some(rate => rate > 0 && rate < 1)`);
      const reversal = await evaluate(`(async () => {
        const panel = document.querySelector('.achbit-session-model__menu');
        const button = document.querySelector('.achbit-session-model__selector');
        const track = panel.querySelector('.achbit-reasoning-slider');
        const motion = track.getAnimations({subtree:true}).find(a => a.playbackRate > 0 && a.playbackRate < 1);
        const before = motion.currentTime;
        button.click();
        await new Promise(requestAnimationFrame);
        const closing = panel.inert;
        button.click();
        await new Promise(requestAnimationFrame);
        return { closing, resumed: panel.isConnected && !panel.inert &&
          track.getAnimations({subtree:true}).includes(motion) && motion.currentTime > before };
      })()`);
      await record('reasoning-slider-reverse-' + effort, reversal, reversal.closing && reversal.resumed);
      await click(trigger);
      await until("!document.querySelector('.achbit-session-model__menu')");
      await click(trigger);
      const reopenedRates = await evaluate(rates);
      const writes = await evaluate("window.__modelPanel.snapshot().writes.filter(write => write.type === 'session.subagent-settings.set').length");
      await record('reasoning-slider-reopen-' + effort, { reopenedRates, writes },
        reopenedRates?.length > 0 && reopenedRates.every(rate => rate === 1) && writes === 1);
      const beforeClose = await evaluate(`(async () => {
        const panel = document.querySelector('.achbit-session-model__menu');
        await Promise.all(panel.getAnimations().map(a => a.finished));
        const track = panel.querySelector('.achbit-reasoning-slider');
        const motion = track.getAnimations({subtree:true}).find(a => a instanceof CSSAnimation);
        document.addEventListener('pointerdown', () => {
          const start = motion.currentTime;
          const exit = window.modelExit = { dismissed: true, fading: false, continued: true };
          requestAnimationFrame(function sample() {
            if (!panel.isConnected) return;
            const style = getComputedStyle(panel);
            exit.dismissed &&= panel.inert && style.pointerEvents === 'none' &&
              document.querySelector('.achbit-session-model__selector').getAttribute('aria-expanded') === 'false';
            if (+style.opacity > 0 && +style.opacity < 1) {
              exit.fading = true;
              exit.continued &&= track.isConnected && motion.currentTime > start && motion.playbackRate === 1;
            }
            requestAnimationFrame(sample);
          });
        }, { once: true });
        return window.__modelPanel.snapshot().writes.length;
      })()`);
      await click('.fixture-main');
      await until("!document.querySelector('.achbit-session-model__menu')");
      const outside = await evaluate('({ ...window.modelExit, writes: window.__modelPanel.snapshot().writes.length })');
      await record('reasoning-slider-outside-' + effort, outside,
        outside.dismissed && outside.fading && outside.continued && outside.writes === beforeClose);
      await click(trigger);
      if (effort !== 'max') continue;
      // Follow the same visible stars, so fading between two unrelated animations cannot pass.
      const motion = await evaluate(`(async () => {
        const field = document.querySelector('.achbit-reasoning-slider__idle');
        const toggle = document.querySelector('.achbit-session-model__subagents');
        const stars = [...field.querySelectorAll('i')];
        const positions = () => stars.map(star => star.getBoundingClientRect().left);
        const orbitWidth = stars[0].parentElement.getBoundingClientRect().width;
        const meanGap = orbitWidth / stars.length;
        // Check the spacing along the flight path independently of each star's local drift.
        const starts = stars.map(star => star.parentElement.getBoundingClientRect().left).sort((a, b) => a - b);
        const gaps = starts.map((x, i) => (starts[i + 1] ?? starts[0] + orbitWidth) - x);
        const gapRange = (Math.max(...gaps) - Math.min(...gaps)) / meanGap;
        let maxGap = 0;
        const samples = [];
        let visible = true;
        for (const enabled of [false, true]) {
          toggle.click();
          const start = performance.now();
          let last = start, previous = positions();
          const speeds = [];
          while (last - start < 1400) {
            await new Promise(requestAnimationFrame);
            const now = performance.now();
            visible &&= stars.every(star => star.isConnected) && getComputedStyle(field).opacity === '1';
            if (now - last < 100) continue;
            const next = positions();
            // Include the gap across the loop seam, even when it sits behind the thumb.
            const ordered = [...next].sort((a, b) => a - b);
            ordered.push(ordered[0] + orbitWidth);
            for (let i = 1; i < ordered.length; i++) maxGap = Math.max(maxGap, ordered[i] - ordered[i - 1]);
            const speedsPx = next.map((x, i) => (previous[i] - x) * 1000 / (now - last)).sort((a,b) => a-b);
            speeds.push(Math.round(speedsPx[Math.floor(stars.length / 2)]));
            previous = next;
            last = now;
          }
          samples.push(enabled ? speeds : speeds.reverse());
        }
        return { visible, samples, meanGap, maxGap, gapRange, orbitWidth, impacts: window.sliderImpacts };
      })()`);
      await record('reasoning-slider-star-spacing', { meanGap: motion.meanGap, maxGap: motion.maxGap },
        motion.meanGap > 0 && motion.maxGap <= motion.meanGap * 2);
      await record('reasoning-slider-spacing-variation', { gapRange: motion.gapRange }, motion.gapRange > 0.4 && motion.gapRange < 1);
      const peakSpeeds = motion.samples.map(speeds => speeds.at(-1));
      await record('reasoning-slider-peak-speed', { peakSpeeds }, peakSpeeds.every(speed => speed < motion.orbitWidth * 0.85));
      await record('reasoning-slider-continuous-motion', motion, motion.visible && motion.impacts === 1 &&
        motion.samples.every(speeds => Math.abs(speeds[0]) < 35 && speeds.at(-1) > 200 &&
          speeds.filter(speed => speed > 35 && speed < 200).length >= 2));
    }
  }
  async function completionChecks() {
    await checkFlatCompletion({ ...controls, navigateEntry });
    await checkCompletionWindow({ ...controls, navigateEntry });
    await checkCompletionSeal({ ...controls, navigateEntry });
    await checkReleaseHighlights(controls);
  }
  const selectFixture = async (label, value) => {
    await evaluate(`(()=>{const e=document.querySelector('select[aria-label="${label}"]');e.value=${JSON.stringify(value)};e.dispatchEvent(new Event('change',{bubbles:true}))})()`);
    await frame();
  };
  if (process.argv.includes('--github-account')) {
    await checkGitHubAccount(controls);
  } else if (process.argv.includes('--plugin-marketplace')) {
    await checkPluginMarketplace({ navigate, evaluate, cmd, until, click, frame, key, type, selectFixture, record });
  } else if (process.argv.includes('--member-rich-scale')) {
    await checkMemberRichScale(controls);
  } else if (process.argv.includes('--rich-format-boundaries')) {
    await checkRichFormatBoundaries(controls);
  } else if (process.argv.includes('--reading-rail')) {
    await checkReadingRail(controls);
    await checkTextReview(controls);
  } else if (process.argv.includes('--approval-message')) {
    await checkApprovalMessages({...controls,type});
  } else if (process.argv.includes('--external-account')) {
    await navigate('external-account');
    await until('document.querySelector("#outcome")?.textContent');
    assert.equal(await evaluate('document.querySelector("#outcome").textContent'), 'passed');
  } else if (process.argv.includes('--collaboration-editors')) {
    await checkCollaborationEditors({ ...controls, type });
  } else if (process.argv.includes('--project-questions')) {
    await checkProjectQuestions({...controls,type});
  } else if (process.argv.includes('--question-reply-sizing')) {
    await checkQuestionReplySizing(controls);
    await checkAnsweredMemberReading(controls);
  } else if (process.argv.includes('--reasoning-slider')) {
    await checkReasoningSliderReopen();
  } else if (process.argv.includes('--settings-hover')) {
    await checkSettingsFill(controls);
  } else if (process.argv.includes('--composer-accessories')) {
    await checkComposerAccessories({ ...controls, type }, process.argv.includes('--baseline'));
  } else if (process.argv.includes('--reader-tree')) {
    await checkReaderTreeReplay(controls);
  } else if (process.argv.includes('--reader-details')) {
    await checkReaderLocationAndSize(controls);
  } else if (process.argv.includes('--reader-split')) {
    await checkReaderSplit(controls);
  } else if (process.argv.includes('--display-plugins')) {
    await checkDisplayPlugins(controls);
  } else if (process.argv.includes('--file-paths')) {
    await checkFilePaths(controls);
  } else if (process.argv.includes('--workbench-edges')) {
    await checkWorkbenchEdges({ ...controls, type });
  } else if (process.argv.includes('--scrollbars')) {
    await checkWorkbenchScrollbarOwners(controls);
    if (process.env.UI_PRODUCT_ROOT) await checkScrollbars({ ...controls, navigateEntry }, '/built-reminder/index.html');
    await checkScrollbars({ ...controls, navigateEntry }, '/built-reminder/completion.html');
  } else if (process.argv.includes('--answered-member-reading')) {
    await checkAnsweredMemberReading(controls);
  } else if (process.argv.includes('--sidebar-mode')) {
    await checkSidebarMode(controls);
  } else if (process.argv.includes('--change-review')) {
    await checkChangeReview(controls);
  } else if (process.argv.includes('--settings-pages')) {
    await checkSettingsPages({ ...controls, type });
  } else if (process.argv.includes('--diff-layout')) {
    await checkDiffLayout(controls);
  } else if (process.argv.includes('--navigation-checks')) {
    await checkDiffLayout(controls);
    await checkChangeReview(controls);
    await checkNavigationRail({ ...controls, type });
    await checkReaderSplit(controls);
    await checkPaneMotion(controls);
    await checkSendEcho({ ...controls, type });
  } else if (process.argv.includes('--long-text')) {
    await checkLongText(controls);
  } else if (process.argv.includes('--artifact-opening-checks')) {
    await checkArtifactOpening(controls);
    if (process.argv.includes('--delivered-sample')) await checkArtifactOpening(controls, true);
  } else if (process.argv.includes('--attachment-checks')) {
    await checkAttachmentThumbnails(controls);
    await checkFileAttachmentCards(controls);
  } else if (process.argv.includes('--live-window-checks')) {
    await checkLiveWindows(controls, process.argv.includes('--baseline'));
  } else if (process.argv.includes('--composer-overlays')) {
    await checkComposerOverlays(controls);
  } else if (process.argv.includes('--unapplied-reminders')) {
    await checkUnappliedReminders(controls);
  } else if (process.argv.includes('--design-checks')) {
    await checkPreviewDesign(controls);
  } else if (process.argv.includes('--preview-checks')) {
    await checkPreviewLayout(controls);
  } else if (process.argv.includes('--review-stabilization')) {
    await checkReviewStabilization(controls);
  } else if (process.argv.includes('--pane-motion')) {
    await checkPaneMotion(controls);
  } else if (process.argv.includes('--release-highlights')) {
    await checkReleaseHighlights(controls);
  } else if (process.argv.includes('--plugin-tip')) {
    await checkPluginTip({ ...controls, type });
  } else if (process.argv.includes('--completion-checks')) {
    await completionChecks();
  } else {
    await checkViewportFollow(controls);
    await checkFileAttachmentCards(controls);
    await checkQuestionReplySizing(controls);
    await checkAnsweredMemberReading(controls);
    await checkProjectQuestions({...controls,type});
    await checkApprovalMessages({...controls,type});
    if (process.argv.includes('--composer-checks')) {
      await checkComposerOverlays(controls);
      await checkAttachmentThumbnails(controls);
    } else await fullSuite();
    await checkSendEcho({ ...controls, type });
  }
  async function fullSuite() {
  // Each check can run alone with a fresh test profile and the standard workbench viewport.
  // Keep preferences within a check, including across its reloads.
  const resetFixture = async () => {
    await cmd('Emulation.setDeviceMetricsOverride', { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });
    await cmd('Emulation.setEmulatedMedia', { features: [] });
    await navigate('ui-components');
    await evaluate('localStorage.clear(); sessionStorage.clear(); true');
  };
  const workbenchControls = { ...controls, type, navigateEntry };
  for (const check of [
    checkWorkbenchScrollbarOwners, checkDisplayPlugins, checkReviewStabilization,
    c => checkScrollbars(c, '/built-reminder/completion.html'),
    checkNavigationRail, checkReadingRail, checkWorkbenchEdges, checkComposerAccessories, checkReaderLocationAndSize,
    checkArtifactOpening, checkLongText, checkLiveWindows, completionChecks, checkUnappliedReminders, checkSettingsPages, checkPluginTip, checkCollaborationEditors,
    checkComposerPluginMentions, checkReaderFileMenu, checkReaderSplit, checkReaderTreeReplay, checkPaneMotion, checkComposerOverlays, checkAttachmentThumbnails,
  ]) {
    await resetFixture();
    await check(workbenchControls);
  }
  await resetFixture();
  const closeButton = '[aria-label="紧凑关闭"]';
  await evaluate(`document.querySelector('${closeButton}').focus()`); await key('Enter');
  assert.equal(await evaluate('document.querySelector("#events").textContent'), 'compact-close');
  await click('[aria-label="禁用控件"]'); await click(closeButton);
  assert.equal(await evaluate('document.querySelector("#events").textContent'), 'compact-close');
  await navigate('model-panel');
  const projectAction = '[data-ui-action="navigation.sidebar.project-create-menu"]';
  const standaloneAction = '[data-ui-action="navigation.sidebar.new-chat"][data-ui-target*=standalone]';
  await evaluate(`document.querySelector('${projectAction}').focus()`); await key('Tab');
  const emptyGroups = await evaluate(`(() => {
    const project = document.querySelector('${projectAction}').getBoundingClientRect();
    const chats = document.querySelector('${standaloneAction}').getBoundingClientRect();
    const settings = document.querySelector('[data-ui-action="navigation.sidebar.settings"]').getBoundingClientRect();
    return { focusReachedChats: document.activeElement.matches('${standaloneAction}'),
      projectSpace: chats.top - project.bottom, chatSpace: settings.top - chats.bottom };
  })()`);
  assert.ok(emptyGroups.focusReachedChats && emptyGroups.projectSpace > 0 && emptyGroups.chatSpace > 0,
    'empty groups retain space and keyboard access: ' + JSON.stringify(emptyGroups));
  await checkReasoningSliderReopen();
  await navigate('composer');
  await evaluate(`(()=>{const select=document.querySelector('select[aria-label="检查模式"]');select.value='message';select.dispatchEvent(new Event('change',{bubbles:true}))})()`); await frame();
  await evaluate(`(()=>{const input=document.querySelector('[data-ui-action="composer.controls.input"]');input.focus();const data=new DataTransfer();data.setData('text/plain',Array.from({length:80},(_,n)=>'line '+n+' alpha beta gamma delta').join('\\n'));input.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:data}))})()`); await frame();
  await until('document.querySelector(".local-agent__paste-toggle")'); await click('.local-agent__paste-toggle'); await click('.local-agent__pasted-text textarea');
  const draftId = await evaluate(`JSON.parse(sessionStorage.getItem('achbit:composer:session:composer-preview')).pastedTexts[0].inputId`);
  await evaluate('void (window.__oldTextarea=document.querySelector(".local-agent__pasted-text textarea"))');
  await cmd('Input.insertText', { text: 'X' }); await frame(); await cmd('Input.insertText', { text: 'Y' }); await frame();
  const pasted = await evaluate(`(()=>{const input=document.querySelector('.local-agent__pasted-text textarea');const draft=JSON.parse(sessionStorage.getItem('achbit:composer:session:composer-preview')).pastedTexts[0];return {sameNode:input===window.__oldTextarea,oldConnected:window.__oldTextarea.isConnected,focusRetained:document.activeElement===input,edited:input.value.includes('XY'),inputId:draft.inputId,viewId:draft.viewId}})()`);
  await record('pasted-text-identity', pasted, pasted.sameNode && pasted.oldConnected && pasted.focusRetained && pasted.edited && pasted.inputId !== draftId && pasted.viewId === draftId);
  await click('[data-ui-action="composer.controls.attachments"]');
  await until(`document.querySelector('[data-ui-action="composer.controls.attachments"][aria-expanded=true]') && document.querySelector(".local-agent__attachment-menu[role=menu]")?.getBoundingClientRect().width`);
  await key('Escape');
  await until('!document.querySelector(".local-agent__attachment-menu[role=menu]")');
  const menu = await evaluate(`(()=>{const trigger=document.querySelector('[data-ui-action="composer.controls.attachments"]');return {expanded:trigger.getAttribute('aria-expanded'),focusReturned:document.activeElement===trigger,focusVisible:trigger.matches(':focus-visible')}})()`);
  await record('attachment-menu-escape', menu, menu.expanded === 'false' && !menu.focusVisible);
  await navigate('approval-model');
  await until('document.querySelector(".model-connection-open")'); await click('.model-connection-open');
  await until('document.querySelector(".model-editor > summary")'); await click('.model-editor > summary');
  const numberSelector = '.model-editor[open] input[type="number"]';
  const savedNumber = await evaluate(`document.querySelector(${JSON.stringify(numberSelector)}).value`);
  await type(numberSelector, String(Number(savedNumber) + 1)); await key('Escape');
  const number = await evaluate(`({detailPresent:Boolean(document.querySelector('.model-breadcrumb')),value:document.querySelector(${JSON.stringify(numberSelector)})?.value,focusRetained:document.activeElement===document.querySelector(${JSON.stringify(numberSelector)})})`);
  await record('number-escape', number, number.detailPresent && number.value === savedNumber && number.focusRetained);
  await click('.model-heading.model-divider button');
  await click('[data-ui-action="settings.model-picker.custom"]');
  const customName = 'dialog[open] .model-editor input:not([type])';
  await type(customName, '手写网关模型');
  await click('[data-ui-action="settings.model-picker.catalog"]');
  await until(`!document.querySelector('${customName}').getClientRects().length`);
  await click('[data-ui-action="settings.model-picker.custom"]');
  const restored = await evaluate(`document.querySelector('${customName}').value`);
  await record('model-picker-draft', { restored }, restored === '手写网关模型');
  // Model help is always visible. Verify the association and real keyboard traversal.
  await evaluate(`document.querySelector('dialog[open] .model-editor .model-wide select').focus()`);
  await key('Tab');
  const contextHelp = await evaluate(`(() => {
    const input = document.querySelector('dialog[open] [name="contextWindowTokens"]');
    const description = document.getElementById(input.getAttribute('aria-describedby'));
    return { focused: input === document.activeElement, visible: !!description?.getClientRects().length,
      text: description?.innerText, inRow: description?.closest('.model-context-row') === input.closest('.model-context-row') };
  })()`);
  await record('model-picker-context-help', contextHelp, contextHelp.focused && contextHelp.visible && contextHelp.inRow
    && ['实际可用上限取决于服务商和账号', 'Your provider and account determine the actual limit'].includes(contextHelp.text));
  await evaluate(`(() => { const actions=[...document.querySelectorAll('dialog[open] .model-editor .model-actions button')];
    const cancel=actions.find(b=>b.getClientRects().length && ['取消','Cancel'].includes(b.textContent.trim()));
    if (!cancel) throw Error('Visible Cancel action missing from the model editor'); cancel.focus(); })()`);
  await key('Tab', 'Tab', 8);
  const draftActions = await evaluate(`(() => {
    const actions = document.querySelector('dialog[open] .model-editor .model-actions');
    return { focusRetained: document.activeElement === actions.querySelector('[role=switch]'),
      hasTestHint: !!actions.querySelector('.settings-field__description') };
  })()`);
  await key('Escape');
  await until('!document.querySelector("dialog[open]")');
  // Only saved models can send a billable probe. Verify its description beside that action.
  const staticHelp = await evaluate(`(() => {
    const description = document.querySelector('.model-editor[open] .model-actions .settings-field__description');
    return { visible: !!description?.getClientRects().length, text: description?.innerText,
      besideTest: description?.previousElementSibling?.matches('button:enabled') &&
        ['探测', 'Test'].includes(description.previousElementSibling.textContent.trim()) };
  })()`);
  await record('model-picker-static-help', { ...draftActions, ...staticHelp }, draftActions.focusRetained &&
    !draftActions.hasTestHint && staticHelp.visible && staticHelp.besideTest &&
    ['发送一次测试请求，计入用量', 'Send one test request that counts towards usage'].includes(staticHelp.text));
  await navigate('approval-model', { dialogHelp: 1 });
  await click('#open-help');
  const hintSelector = 'dialog[open] #dialog-help';
  const anchor = await evaluate(`(() => {
    const button = document.querySelector('${hintSelector}');
    button.scrollIntoView({ block: 'center' });
    const rect = button.getBoundingClientRect();
    return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  })()`);
  await frame();
  const movePointer = async (x, y) => { await cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }); await frame(); };
  await movePointer(anchor.x, anchor.y);
  const help = await evaluate(`(() => {
    const button = document.querySelector('${hintSelector}');
    const tooltip = document.getElementById(button.getAttribute('aria-describedby'));
    const rect = tooltip?.getBoundingClientRect();
    return { id: tooltip?.id, x: rect?.left + rect?.width / 2, y: rect?.top + rect?.height / 2 };
  })()`);
  // Travel through the actual gap and validate the entire gesture, including the top-layer hit target.
  for (let step = 1; step <= 12; step++) {
    await movePointer(anchor.x + (help.x - anchor.x) * step / 12, anchor.y + (help.y - anchor.y) * step / 12);
  }
  const readable = await evaluate(`(() => {
    const tip = document.getElementById(${JSON.stringify(help.id)});
    return tip?.matches(':popover-open') && tip.contains(document.elementFromPoint(${help.x}, ${help.y}));
  })()`);
  await key('Escape');
  const modalRemained = await evaluate("!!document.querySelector('dialog[open]') && !document.querySelector('[role=tooltip]:popover-open')");
  await record('settings-help-pointer-and-nested-escape', { readable, modalRemained }, readable && modalRemained);
  await evaluate(`(() => { const actions=[...document.querySelectorAll('dialog[open] button')];
    const cancel=actions.find(b=>b.getClientRects().length && ['取消','Cancel'].includes(b.textContent.trim()));
    if (!cancel) throw Error('Visible Cancel action missing from the help dialog'); cancel.focus(); })()`);
  await key('Tab', 'Tab', 8);
  const hintFocused = await evaluate(`document.activeElement.matches('${hintSelector}') && !!document.querySelector('[role=tooltip]:popover-open')`);
  await key('Escape');
  const focusRetained = await evaluate(`document.activeElement.matches('${hintSelector}') && !document.querySelector('[role=tooltip]:popover-open')`);
  await record('settings-help-keyboard-focus', { hintFocused, focusRetained }, hintFocused && focusRetained);
  await key('Escape');
  await until('!document.querySelector("dialog[open]")');
  const open = async mode => { await navigate('path-picker'); await click('#open-' + mode); await until('window.__sharedControlsAudit.observe().address==="/audit/A" && !window.__sharedControlsAudit.snapshot().requests.some(x=>x.status==="pending")'); await frame(); };
  const go = async path => { await type('.ws-open-dialog__address', path); await key('Enter'); await frame(); };
  await open('directory'); await go('/audit/missing/child'); await until('Boolean(window.__sharedControlsAudit.observe().error)');
  const failed = await evaluate('window.__sharedControlsAudit.check()'); await click('.ws-open-dialog__footer-actions button[data-variant="primary"]');
  const failedAfter = await evaluate('window.__sharedControlsAudit.snapshot()');
  await record('failed-navigation', { before: failed, after: failedAfter }, failed.dom.confirmDisabled && failedAfter.confirmations.length === 0);
  await open('directory'); await go('/audit/slow-B');
  const waiting = await evaluate('window.__sharedControlsAudit.check()'); await click('.ws-open-dialog__footer-actions button[data-variant="primary"]');
  const waitingAfter = await evaluate('window.__sharedControlsAudit.snapshot()');
  await record('pending-navigation', { before: waiting, after: waitingAfter }, waiting.dom.confirmDisabled && waitingAfter.confirmations.length === 0);
  await go('/audit/C'); await until('!window.__sharedControlsAudit.snapshot().requests.some(x=>x.path==="/audit/C"&&x.status==="pending")');
  await evaluate(`(()=>{const row=window.__sharedControlsAudit.snapshot().requests.find(x=>x.path==='/audit/slow-B'&&x.status==='pending');window.__sharedControlsAudit.release(row.id)})()`); await frame();
  const race = await evaluate('window.__sharedControlsAudit.check()'); await record('latest-navigation-wins', race, race.dom.address === '/audit/C');
  await open('directory'); await go('/audit/slow-B');
  await type('.ws-open-dialog__address', '/audit/draft');
  await evaluate("window.__sharedControlsAudit.release(window.__sharedControlsAudit.snapshot().requests.find(x => x.status === 'pending').id)");
  await until('document.querySelector(".ws-open-dialog__entry")');
  const draft = await evaluate('window.__sharedControlsAudit.observe()');
  await record('preserve-unsubmitted-address', draft, draft.address === '/audit/draft' && draft.confirmDisabled);
  await open('file'); const focus = [];
  for (let index = 0; index < 18; index++) {
    await key('Tab'); const item = await evaluate('window.__sharedControlsAudit.observe().activeElement'); focus.push(item);
    if (item.isFileEntry && item.text.trim() === 'one.txt') break;
  }
  await key(' ', 'Space'); const selected = await evaluate('window.__sharedControlsAudit.observe()');
  await key('Enter'); const confirmed = await evaluate('window.__sharedControlsAudit.snapshot()');
  await record('file-keyboard-selection', { focus, selected, confirmed }, focus.some(item => item.isFileEntry && item.text.trim() === 'one.txt') && selected.confirmDisabled === false && confirmed.confirmations.at(-1)?.path === '/audit/A/one.txt');
  await navigate('settings-layout');
  await selectFixture('Page', 'appearance');
  for (const width of [900, 380]) {
    await selectFixture('Panel width', String(width));
    const rows = [];
    for (const [selector, leading] of [['.appearance-font-details', true], ['.settings-palette', true], ['.appearance-theme-library', false]]) {
      const summary = selector + ' > summary';
      await until(`document.querySelector('${summary}')`);
      await evaluate(`document.querySelector('${summary}').focus()`); await key('Enter');
      assert.ok(await evaluate(`document.querySelector('${selector}').open`), selector + ' Enter');
      await key(' ', 'Space');
      await evaluate(`Promise.allSettled(document.querySelector('${summary}').getAnimations({subtree:true}).map(a=>a.finished)).then(()=>true)`);
      const row = await evaluate(`(()=>{const summary=document.querySelector('${summary}'), arrow=summary.querySelector('.ac-disclosure-summary__chevron');
        const label=[...summary.childNodes].find(n=>n!==arrow && n.textContent.trim()), range=document.createRange();
        range.selectNodeContents(label);const a=arrow.getBoundingClientRect(), l=range.getBoundingClientRect(), s=summary.getBoundingClientRect();
        return {control:summary.dataset.uiComponent,closed:!summary.parentElement.open,arrows:summary.querySelectorAll('svg').length,
          bounds:{summary:[s.left,s.right],arrow:[a.left,a.right],label:[l.left,l.right]},
          marker:getComputedStyle(summary).listStyleType,leading:a.right<=l.left+1,trailing:l.right<=a.left+1,
          fits:a.left>=s.left-1 && a.right<=s.right+1 && l.left>=s.left-1 && l.right<=s.right+1};})()`);
      rows.push({ selector, ...row, positioned: leading ? row.leading : row.trailing });
    }
    await record('settings-disclosures-' + width, rows, rows.every(r=>r.closed && r.control==='DisclosureSummary' && r.arrows===1 && r.marker==='none' && r.positioned && r.fits));
  }
  await selectFixture('Page', 'plugins');
  await until('document.querySelector(".settings-disclosure > summary")');
  await evaluate('document.querySelector(".settings-disclosure > summary").focus()'); await key('Enter');
  const plugin = await evaluate(`(()=>{const s=document.activeElement;return {control:s.dataset.uiComponent,open:s.parentElement.open,arrows:s.querySelectorAll('svg').length}})()`);
  await record('plugin-disclosure', plugin, plugin.control==='DisclosureSummary' && plugin.open && plugin.arrows===1);
  await checkPluginMarketplace({ navigate, evaluate, cmd, until, click, frame, key, type, selectFixture, record });
  await checkPreviewLayout(controls);
  await checkRichFormatBoundaries({ navigate, evaluate, cmd, until, frame, record });
  }
  assert.ok(results.every(result => result.pass), 'see the retained browser result for failed invariants');
  await call('Browser.close');
} finally {
  ws?.close();
  if (browser?.pid && browser.exitCode === null && browser.signalCode === null) {
    const exited = once(browser, 'exit'); browser.kill(); await exited;
  }
  // Chrome's updater may inherit stderr long after the browser has exited.
  // Release our pipe without waiting for unrelated processes to close it.
  browser?.stderr?.destroy();
  await new Promise(done => server.close(done));
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
