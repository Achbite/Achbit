// The dock shares the editor rim with a moving pet. Reserve only the space actually occupied at
// the controls' x coordinates. This is window-local presentation, never draft or scroll state.
export function observeComposerAccessories(dock: HTMLElement, attach?: (dock: HTMLElement | null) => void) {
  const shell = dock.parentElement!;
  let attached = false, lift = 0;
  let observed = new Set<Element>();
  let viewport: Element | null = null;
  const put = (key: string, px: number) => {
    const value = `${Math.max(0, Math.ceil(px))}px`;
    if (dock.style.getPropertyValue(key) !== value) dock.style.setProperty(key, value);
  };
  const measure = () => {
    const bounds = dock.getBoundingClientRect();
    // A plugin slot first commits into a detached host, or can later remove the host entirely.
    const live = dock.isConnected && shell.getBoundingClientRect().width > 0;
    if (live !== attached) { attached = live; attach?.(live ? dock : null); }
    if (!live || !bounds.width) return;
    const scale = shell.offsetWidth ? shell.getBoundingClientRect().width / shell.offsetWidth : 1;
    // The centered dock can be narrower than its pane. Use the pane's right
    // gutter for the jump, including when only the Reader divider moves.
    if (viewport) {
      const width = viewport.clientWidth + 'px';
      if (shell.style.getPropertyValue('--accessory-pane-width') !== width) shell.style.setProperty('--accessory-pane-width', width);
    }
    const controls = [...dock.children].map(el => el.getBoundingClientRect()).filter(r => r.width && r.height);
    const obstacles = [...shell.querySelectorAll('.composer-pet[data-positioned] :is(.composer-pet__view,.composer-pet__zzz,.composer-pet__ball:not([hidden]))')]
      .map(el => el.getBoundingClientRect()).filter(r => r.width && r.height);
    let next = 0, extra = 0;
    const gap = 4 * scale;
    for (const c of controls) for (const p of obstacles) {
      if (p.left >= c.right + gap || p.right <= c.left - gap || p.bottom <= c.top + lift * scale - gap) continue;
      next = Math.max(next, (c.bottom + lift * scale - p.top + gap) / scale);
    }
    const naturalTop = bounds.top + lift * scale;
    lift = Math.max(0, Math.ceil(next));
    put('--accessory-rise', lift);
    const top = naturalTop - lift * scale;
    const list = dock.querySelector<HTMLElement>('.conversation-change-list:not([hidden])');
    if (list) {
      const panel = list.getBoundingClientRect();
      const anchor = dock.querySelector('.conversation-changes-heading')?.getBoundingClientRect();
      for (const p of obstacles) if (p.right > panel.left && p.left < panel.right)
        extra = Math.max(extra, (top - p.top + gap) / scale);
      // Keep the pointer path open from the centered trigger to the popup above the pet.
      put('--file-list-bridge', extra + (anchor ? Math.max(0, (anchor.top - dock.getBoundingClientRect().top) / scale) : 0));
      const owner = shell.closest('.local-agent');
      const surface = owner?.querySelector(owner.matches('.local-agent--expanded') ? '.local-agent__reader' : '.local-agent__viewport');
      const ceiling = Math.max(0, surface?.getBoundingClientRect().top ?? 0) + 8 * scale;
      // Leave the preview heading and a few code lines above the list on short screens.
      // When even that won't fit, keep at least two file rows reachable if possible.
      const above = top / scale - extra;
      put('--file-list-room', Math.min(above - ceiling / scale, Math.max(88, above - 120)));
    }
    put('--file-list-rise', extra);
  };
  const resize = new ResizeObserver(measure);
  const pet = new MutationObserver(measure);
  let rail: Element | null = null;
  const bind = () => {
    const nextRail = shell.querySelector('.composer-pet');
    if (rail !== nextRail) {
      pet.disconnect(); rail = nextRail;
      if (rail) pet.observe(rail, { subtree: true, attributes: true, attributeFilter: ['style','hidden','data-positioned'], childList: true });
    }
    viewport = shell.closest('.local-agent')?.querySelector('.local-agent__viewport') ?? null;
    const next = new Set<Element>([shell, dock, ...dock.children, ...(viewport ? [viewport] : [])]);
    for (const node of observed) if (!next.has(node)) resize.unobserve(node);
    for (const node of next) if (!observed.has(node)) resize.observe(node);
    observed = next; measure();
  };
  const contents = new MutationObserver(bind);
  contents.observe(shell, { subtree:true, childList:true, attributes:true, attributeFilter:['hidden','aria-expanded','class'] });
  bind();
  return () => { contents.disconnect(); resize.disconnect(); pet.disconnect(); if (attached) attach?.(null); };
}
