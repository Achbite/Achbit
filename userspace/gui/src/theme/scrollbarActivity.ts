import './nativeControls.css';

// Leave time to move from the wheel/trackpad to the thumb before it fades.
const idleDelayMs = 1400;
// While the pointer rests on the rail, keep the thumb and re-check until it leaves.
const holdDelayMs = 200;
const activityAttribute = 'data-ac-scrolling';

type PointerPosition = { x: number; y: number };

// clientWidth already includes padding. Keep a revealed thumb only inside the
// native scrollbar lane, in the element's own (possibly zoomed) coordinates.
function pointerOnRail(element: Element, position: PointerPosition): boolean {
  if (!(element instanceof HTMLElement) || !element.isConnected || element.scrollHeight <= element.clientHeight) return false;
  const rect = element.getBoundingClientRect();
  if (!rect.width || !rect.height) return false;
  const x = (position.x - rect.left) * element.offsetWidth / rect.width;
  const y = (position.y - rect.top) * element.offsetHeight / rect.height;
  if (y < element.clientTop || y >= element.clientTop + element.clientHeight) return false;
  const style = getComputedStyle(element);
  if (!['auto', 'scroll', 'overlay'].includes(style.overflowY) || style.scrollbarWidth === 'none') return false;
  const left = parseFloat(style.borderLeftWidth) || 0;
  const right = element.offsetWidth - (parseFloat(style.borderRightWidth) || 0);
  const gutter = right - left - element.clientWidth;
  const lane = gutter > 0 ? gutter : parseFloat(style.getPropertyValue('--ac-scroll-size'));
  const atLeft = gutter > 0 ? element.clientLeft > left + 0.5 : style.direction === 'rtl';
  return atLeft ? x >= left && x < left + lane : x >= right - lane && x < right;
}

export function installScrollbarActivity(doc: Document): () => void {
  const pending = new Map<Element, ReturnType<typeof setTimeout>>();
  let pointer: PointerPosition | null = null;

  function schedule(scroller: Element, delay: number) {
    const previous = pending.get(scroller);
    if (previous !== undefined) clearTimeout(previous);
    pending.set(scroller, setTimeout(() => {
      pending.delete(scroller);
      if (pointer && pointerOnRail(scroller, pointer)) {
        // Hold the revealed thumb while the pointer stays on its rail; leaving fades it.
        schedule(scroller, holdDelayMs);
        return;
      }
      scroller.removeAttribute(activityAttribute);
    }, delay));
  }

  function onScroll(event: Event) {
    const scroller = event.target === doc ? doc.scrollingElement : event.target;
    if (!(scroller instanceof Element)) return;

    // Each viewport owns its deadline, including scroll events from nested panes.
    if (!pending.has(scroller)) scroller.setAttribute(activityAttribute, '');
    schedule(scroller, idleDelayMs);
  }

  function onPointerMove(event: PointerEvent) {
    pointer = event.buttons === 0 && event.pointerType !== 'touch' ? { x: event.clientX, y: event.clientY } : null;
  }

  function onPointerLeave() {
    pointer = null;
  }

  const root = doc.documentElement;
  doc.addEventListener('scroll', onScroll, { capture: true, passive: true });
  doc.addEventListener('pointermove', onPointerMove, { capture: true, passive: true });
  root.addEventListener('pointerleave', onPointerLeave);
  doc.defaultView?.addEventListener('blur', onPointerLeave);
  return () => {
    doc.removeEventListener('scroll', onScroll, true);
    doc.removeEventListener('pointermove', onPointerMove, true);
    root.removeEventListener('pointerleave', onPointerLeave);
    doc.defaultView?.removeEventListener('blur', onPointerLeave);
    for (const [scroller, timer] of pending) {
      clearTimeout(timer);
      scroller.removeAttribute(activityAttribute);
    }
    pending.clear();
  };
}
