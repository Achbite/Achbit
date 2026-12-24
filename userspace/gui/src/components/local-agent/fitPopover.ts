export function fitPopover(menu: HTMLElement | null, surface: 'project' | 'preview') {
  const project = surface === 'project';
  const owner = menu?.closest<HTMLElement>(project ? '.project-overview' : '.local-agent__viewport');
  const anchor = menu?.closest<HTMLElement>(project ? '.project-bus-tools' : '.interactive-preview__controls');
  if (!menu || !anchor || !owner) return;
  const sticky = project && owner.querySelector('.project-rail-heading');
  const composer = !project && owner.closest('.local-agent')?.querySelector('.local-agent__composer-shell');
  // The usage widget may remount on a breakpoint and move a frame after the rail.
  function railLimit(rect: DOMRect, bottom: number) {
    if (!project || !owner) return bottom;
    const usage = Array.from(document.querySelectorAll('.ac-usage__summary'), (el) =>
      el.getBoundingClientRect(),
    ).find((r) => r.width && r.x < rect.right && r.right > rect.left);
    const reserve = parseFloat(getComputedStyle(owner).scrollPaddingBottom) || 0;
    return Math.min(bottom - reserve, usage?.top ?? bottom);
  }
  function place() {
    if (!menu?.isConnected || !anchor || !owner) return;
    const b = anchor.getBoundingClientRect(),
      view = owner.getBoundingClientRect();
    const head = Math.max(view.top, sticky ? sticky.getBoundingClientRect().bottom : 0);
    let foot = Math.min(innerHeight, view.bottom);
    if (composer && composer.getBoundingClientRect().height)
      foot = Math.min(foot, composer.getBoundingClientRect().top);
    foot = railLimit(b, foot);
    const up = b.top - head - 11,
      down = foot - b.bottom - 11;
    const above = down < menu.scrollHeight + 2 && up > down;
    menu.toggleAttribute('data-above', above);
    menu.style.maxHeight = Math.max(45, Math.floor(Math.min(above ? up : down, project ? 370 : 550))) + 'px';
  }
  function onResize() {
    if (project && anchor && owner) {
      const rect = anchor.getBoundingClientRect(),
        view = owner.getBoundingClientRect();
      const top = sticky ? sticky.getBoundingClientRect().bottom : view.top;
      const bottom = railLimit(rect, Math.min(innerHeight, view.bottom));
      if (rect.bottom > bottom - 8) owner.scrollTop += rect.bottom - bottom + 8;
      else if (rect.top < top + 8) owner.scrollTop += rect.top - top - 8;
    }
    place();
  }
  let frame = 0;
  const resize = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(onResize);
  };
  const watch = new ResizeObserver(resize);
  for (const target of [owner, anchor, sticky, composer]) if (target) watch.observe(target);
  onResize();
  window.addEventListener('resize', resize);
  window.addEventListener('scroll', place, true);
  return () => {
    cancelAnimationFrame(frame);
    watch.disconnect();
    window.removeEventListener('resize', resize);
    window.removeEventListener('scroll', place, true);
    menu.style.removeProperty('max-height');
    menu.removeAttribute('data-above');
  };
}
