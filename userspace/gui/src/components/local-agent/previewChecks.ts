// Runs in the opaque preview frame. Only bounded counts and CSS pixels leave the document.
export function installPreviewChecks(limit: number) {
  if (typeof document.elementFromPoint !== 'function') return;
  let timer = 0, last = '', pendingSince = 0;
  // Test only missed centers. A scrolled-out option may be behind a perfectly usable footer.
  const outsideScrollArea = (element: HTMLElement, x: number, y: number) => {
    for (let parent = element.parentElement; parent && parent !== document.body; parent = parent.parentElement) {
      const box = parent.getBoundingClientRect();
      if (x >= box.left && x < box.right && y >= box.top && y < box.bottom) continue;
      const style = getComputedStyle(parent);
      if ((x < box.left || x >= box.right) && /^(auto|scroll)$/.test(style.overflowX) && parent.scrollWidth > parent.clientWidth) return true;
      if ((y < box.top || y >= box.bottom) && /^(auto|scroll)$/.test(style.overflowY) && parent.scrollHeight > parent.clientHeight) return true;
    }
    return false;
  };
  const measure = () => {
    pendingSince = 0;
    if (!innerWidth || !innerHeight || !document.body) return;
    const controls = document.querySelectorAll<HTMLElement>(
      'button, input:not([type="hidden"]), textarea, select, a[href], [role="button"], [contenteditable="true"]',
    );
    let checked = 0, outside = 0, obstructed = 0;
    for (let i = 0; i < Math.min(limit, controls.length); i++) {
      const el = controls[i];
      if (el.matches(':disabled') || el.closest('[inert],[aria-disabled="true"]')) continue;
      const box = el.getBoundingClientRect();
      if (!box.width || !box.height || getComputedStyle(el).visibility !== 'visible') continue;
      const x = box.left + box.width / 2, y = box.top + box.height / 2;
      if (x < 0 || x >= innerWidth || y < 0 || y >= innerHeight) { outside++; continue; }
      const hit = document.elementFromPoint(x, y);
      if (!el.contains(hit) && hit?.closest('label')?.control !== el) {
        if (outsideScrollArea(el, x, y)) { outside++; continue; }
        obstructed++;
      }
      checked++;
    }
    const report = { width: innerWidth, height: innerHeight, checked, outside, obstructed, partial: controls.length > limit };
    const signature = JSON.stringify(report);
    if (signature === last) return;
    last = signature;
    parent.postMessage({ type: 'achbit:preview', kind: 'check', ...report }, '*');
  };
  // Coalesce transitions. Continuous playback must not cause a layout scan per frame.
  const schedule = () => {
    const now = performance.now();
    if (!pendingSince) pendingSince = now;
    clearTimeout(timer);
    // Animated content may never settle. Sample it at most once a second.
    timer = window.setTimeout(measure, Math.min(120, Math.max(0, pendingSince + 1000 - now)));
  };
  const start = () => {
    const changes = new MutationObserver(schedule);
    changes.observe(document.body, { childList: true, subtree: true, attributes: true,
      attributeFilter: ['class', 'style', 'disabled', 'aria-disabled', 'inert', 'hidden', 'open'] });
    addEventListener('scroll', schedule, true);
    addEventListener('resize', schedule);
    addEventListener('transitionend', schedule);
    addEventListener('load', schedule, true);
    document.fonts?.addEventListener('loadingdone', schedule);
    addEventListener('pagehide', event => {
      if (event.persisted) return;
      changes.disconnect();
      clearTimeout(timer);
      removeEventListener('scroll', schedule, true);
      removeEventListener('resize', schedule);
      removeEventListener('transitionend', schedule);
      removeEventListener('load', schedule, true);
      document.fonts?.removeEventListener('loadingdone', schedule);
    });
    schedule();
  };
  document.addEventListener('DOMContentLoaded', start, { once: true });
}

export const previewControlLimit = 128;

export interface PreviewCheck {
  width: number;
  height: number;
  checked: number;
  outside: number;
  obstructed: number;
  partial: boolean;
}

export function readPreviewCheck(data: Record<string, unknown>): PreviewCheck | null {
  const { width, height, checked, outside, obstructed, partial } = data;
  const count = (n: unknown): n is number => typeof n === 'number' && Number.isSafeInteger(n) && n >= 0;
  if (!count(width) || !width || !count(height) || !height || !count(checked) || !count(outside)
    || !count(obstructed) || obstructed > checked || checked + outside > previewControlLimit || typeof partial !== 'boolean') return null;
  return { width, height, checked, outside, obstructed, partial };
}

export function previewCheckState(report: PreviewCheck) {
  if (report.obstructed) return 'obstructed';
  if (report.partial) return 'partial';
  return report.outside ? 'outside' : 'measured';
}
