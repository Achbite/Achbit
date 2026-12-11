import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const palette = JSON.parse(await readFile(new URL('../../../../config/ui/palette.json', import.meta.url), 'utf8'));
const notice = { session: 'session:seal-review-0123456789abcdef', body: '复核首页的键盘导航', title: '任务已完成', open: '查看会话', dismiss: '关闭提醒' };
const entry = '/built-reminder/completion.html';

// This observer runs only in the test browser. Sample the actual animations before a slow
// font load or screenshot can finish them; no production clock or action is substituted.
function observeEntrance() {
  const observer = new MutationObserver(() => {
    if (!document.querySelector('#open')) return;
    observer.disconnect();
    window.entrance = document.getAnimations().filter(a => a instanceof CSSAnimation);
    for (const a of window.entrance) a.pause();
  });
  observer.observe(document, { subtree: true, childList: true });
}
function pose() {
  const find = selector => document.querySelector(selector);
  const hit = (part, target) => {
    const { x, y, width, height } = part.getBoundingClientRect();
    return target.contains(document.elementFromPoint(x + width / 2, y + height / 2));
  };
  const open = find('#open'), close = find('#dismiss'), body = find('#body');
  const fill = find('.reminder-stamp-fill'), check = find('[data-ui-icon="check"] path');
  const scale = fill ? new DOMMatrix(getComputedStyle(fill).transform).a : null;
  return { y: body.getBoundingClientRect().top, scale, dash: parseFloat(getComputedStyle(check).strokeDashoffset),
    text: body.innerText, openHit: hit(body, open), closeHit: hit(close, close),
    cueHit: !!find('[data-ui-icon="chevronRight"]') && hit(find('[data-ui-icon="chevronRight"]'), open),
    lines: Math.round(body.clientHeight / parseFloat(getComputedStyle(body).lineHeight)),
    idWidth: find('#id').clientWidth, clippedId: find('#id').scrollWidth > find('#id').clientWidth,
    fits: document.documentElement.scrollWidth === innerWidth && document.documentElement.scrollHeight <= innerHeight + 1 };
}
const fit = p => p.fits && p.openHit && p.closeHit && p.cueHit && p.idWidth > 0;
function luminance(rgb) {
  const linear = rgb.map(n => n / 255).map(v => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4);
  return linear[0] * .2126 + linear[1] * .7152 + linear[2] * .0722;
}
function ratio(a, b) { const [lo, hi] = [luminance(a), luminance(b)].sort((l, r) => l - r); return (hi + .05) / (lo + .05); }

export async function checkCompletionSeal({ navigate, navigateEntry, evaluate, cmd, click, key, until, frame, record }) {
  const media = (mode, motion, forced = 'none') => cmd('Emulation.setEmulatedMedia', { features: [
    { name: 'prefers-color-scheme', value: mode }, { name: 'prefers-reduced-motion', value: motion }, { name: 'forced-colors', value: forced },
  ] });
  const { identifier } = await cmd('Page.addScriptToEvaluateOnNewDocument', { source: `(${observeEntrance})()` });
  try {
    await media('light', 'no-preference');
    await navigateEntry(entry, notice);
    const duration = await evaluate('Math.max(0, ...entrance.map(a=>a.effect.getComputedTiming().endTime))');
    const at = async fraction => {
      await evaluate(`entrance.forEach(a=>{a.currentTime=${duration * fraction}})`); await frame();
      return evaluate(`(${pose})()`);
    };
    const start = await at(0), mid = await at(.5);
    await record('completion-seal-mid', { duration, start, mid }, fit(start) && fit(mid) && start.scale < mid.scale && mid.dash > 0);
    const end = await at(1);
    await record('completion-seal-end', end, fit(end) && start.y > end.y && mid.dash < start.dash && end.dash === 0 && end.scale === 1);
    assert.ok(duration > 0 && duration < 500, `expected a brief visible entrance, observed ${duration} ms`);
    await evaluate('entrance.forEach(a=>a.finish())'); await key('Tab'); await key('Tab');
    assert.equal(await evaluate('document.activeElement.id'), 'dismiss');
    assert.equal(await evaluate('document.getAnimations().filter(a=>a instanceof CSSAnimation).length'), 0, 'focus does not replay the seal');

    // A desktop shell can construct a hidden window and present it afterwards.
    const hiddenWindow = await cmd('Page.addScriptToEvaluateOnNewDocument', { source:
      "Object.defineProperty(document, 'visibilityState', {configurable:true, get:()=>window.noticeVisibility ?? 'hidden'})" });
    try {
      await navigateEntry(entry, notice);
      const sealState = () => evaluate(`(() => {
        const check = document.querySelector('[data-ui-icon="check"] path');
        return { dash: parseFloat(getComputedStyle(check).strokeDashoffset), motion: check.getAnimations().length };
      })()`);
      const present = async visibility => {
        await evaluate(`window.noticeVisibility=${JSON.stringify(visibility)};document.dispatchEvent(new Event('visibilitychange'))`);
        return sealState();
      };
      const hidden = await sealState();
      const shown = await present('visible');
      const covered = await present('hidden');
      const reopened = await present('visible');
      await record('completion-seal-first-visible', { hidden, shown, covered, reopened },
        hidden.dash === 0 && hidden.motion === 0 && shown.motion === 1 &&
        covered.dash === 0 && covered.motion === 0 && reopened.dash === 0 && reopened.motion === 0);
    } finally {
      await cmd('Page.removeScriptToEvaluateOnNewDocument', { identifier: hiddenWindow.identifier });
    }

    // Resolve the source appearance with the real settings document, token aliases and capture
    // function. Each navigation below is a separate receiving document, just as in the shell.
    await navigate('settings-layout');
    const custom = { name: 'Custom', light: { 'surface': '#eee6f7', 'surface-raised': '#faf5ff', 'foreground-strong': '#321a43', muted: '#584562', success: '#28004b20' },
      dark: { surface: '#161124', 'surface-raised': '#242034', 'foreground-strong': '#ffe2f1', muted: '#d6bdda', success: '#331931' } };
    const samples = await evaluate(`(()=>{const root=document.documentElement, surface=document.querySelector('.fixture-panel'), samples=[];
      for(const {name,...modes} of ${JSON.stringify([{ name: 'Achbit', light: {}, dark: {} }, ...palette.themes, custom])}) for(const [mode,fields] of Object.entries(modes)) {
        root.dataset.theme=mode;const keys=[];
        for(const [field,color] of Object.entries(fields)){const key=field==='accent'?'--ac-custom-'+mode+'-accent':'--ac-theme-'+mode+'-'+field;root.style.setProperty(key,color);keys.push(key)}
        if(name==='Custom'){
          surface.style.setProperty('--ac-foreground-strong',mode==='dark'?'#f9dcee':'#341348');
          if(mode==='dark')surface.style.setProperty('--ac-success','rgb(64 38 80 / .85)');
        }
        root.style.setProperty('--ac-ui-font-scale',String(18/14));const appearance=window.captureCompletionAppearance(mode==='dark'?'en-US':'zh-CN',surface);
        const token=key=>getComputedStyle(surface).getPropertyValue('--ac-'+key).trim();
        samples.push({name,mode,appearance,colors:['surface','surface-raised','foreground-strong','muted','success'].map(token)});
        keys.forEach(key=>root.style.removeProperty(key));surface.style.removeProperty('--ac-foreground-strong');surface.style.removeProperty('--ac-success');
      }return samples})()`);
    for (const { name, mode, appearance, colors } of samples) {
      // Deliberately set the OS opposite to the app. Include maximum type and long identities.
      await media(mode === 'dark' ? 'light' : 'dark', 'reduce');
      const dark = mode === 'dark', customSample = name === 'Custom';
      const body = dark ? 'Review the shared keyboard shortcuts throughout the application and settings' : '复核首页、搜索面板和设置页切换焦点后的键盘导航';
      await cmd('Emulation.setDeviceMetricsOverride', { width: customSample ? 285 : 360, height: 116, deviceScaleFactor: 1, mobile: false });
      await navigateEntry(entry, { ...notice, body, title: dark ? 'Task completed' : notice.title, appearance });
      const layout = await evaluate(`(${pose})()`);
      // Resolve to pixels with the browser, including alpha compositing before contrast measurement.
      const actual = await evaluate(`(()=>{const $=s=>document.querySelector(s),css=(s,p)=>getComputedStyle($(s))[p];
        const c=document.createElement('canvas');c.width=c.height=1;const ctx=c.getContext('2d',{willReadFrequently:true});
        const pixel=(...colors)=>{ctx.clearRect(0,0,1,1);for(const color of colors){ctx.fillStyle=color;ctx.fillRect(0,0,1,1)}return [...ctx.getImageData(0,0,1,1).data]};
        const field=css('body','backgroundColor'),paper=css('.reminder-card','backgroundColor'),title=css('#body','color'),muted=css('.reminder-context','color'),fill=css('.reminder-stamp-fill','backgroundColor');
        const resolved=[field,paper,title,muted,fill].map(v=>pixel(v)),expected=${JSON.stringify(colors)}.map(v=>pixel(v));
        return {matches:JSON.stringify(resolved)===JSON.stringify(expected),theme:document.documentElement.dataset.theme,
          paper:pixel(field,paper),fill:pixel(field,paper,fill),ink:pixel(field,paper,fill,css('[data-ui-icon="check"]','color')),
          title:pixel(field,paper,title),status:pixel(field,paper,css('#title','color')), motion:entrance.length, reduced:matchMedia('(prefers-reduced-motion:reduce)').matches};})()`);
      const ratios = { check: ratio(actual.fill, actual.ink), title: ratio(actual.paper, actual.title), status: ratio(actual.paper, actual.status) };
      await record(`completion-theme-${name.replaceAll(' ', '-')}-${mode}`, { ...actual, ratios, layout }, actual.theme === mode && actual.matches && actual.reduced && !actual.motion && layout.scale === 1 && layout.dash === 0 && fit(layout) && layout.lines === 2 && layout.clippedId && ratios.check >= 3 && ratios.title >= 4.5 && ratios.status >= 4.5);
    }
    for (const [mode, appearance] of [['light', null], ['dark', '{invalid']]) {
      await media(mode, 'reduce', 'active');
      await navigateEntry(entry, appearance ? { ...notice, appearance } : notice);
      const fallback = await evaluate(`(()=>{const el=document.querySelector('.reminder-stamp-fill'),check=document.querySelector('[data-ui-icon="check"]');return {mode:document.documentElement.dataset.theme,fill:getComputedStyle(el).backgroundColor,ink:getComputedStyle(check).color,active:matchMedia('(forced-colors:active)').matches}})()`);
      await record(`completion-system-${mode}`, fallback, fallback.active && fallback.mode === mode && fallback.fill !== fallback.ink && fit(await evaluate(`(${pose})()`)));
    }
    // A long bridge failure remains scrollable without covering open or dismiss.
    await evaluate(`window.__TAURI__={core:{invoke:async()=>{throw Error('fixture_open_failed: '+ 'details/'.repeat(40))}}}`);
    await click('#open'); await until('document.querySelector("#error").textContent.includes("fixture_open_failed")');
    const error = await evaluate(`(()=>{const e=document.querySelector('#error'),r=e.getBoundingClientRect();e.scrollTop=e.scrollHeight;return {bottom:r.bottom,height:r.height,scroll:e.scrollTop,inside:r.bottom<=innerHeight&&r.top>=0}})()`);
    await record('completion-seal-error', error, error.inside && error.height >= 16 && error.scroll > 0 && fit(await evaluate(`(${pose})()`)));
  } finally {
    await cmd('Page.removeScriptToEvaluateOnNewDocument', { identifier });
    await cmd('Emulation.setEmulatedMedia', { features: [] });
  }
}
