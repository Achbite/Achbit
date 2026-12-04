import './nativeControls.css';

// Leave time to move from the wheel/trackpad to the thumb before it fades.
const idleDelayMs = 1400;
const activityAttribute = 'data-ac-scrolling';

export function installScrollbarActivity(doc: Document): () => void {
  const pending = new Map<Element, ReturnType<typeof setTimeout>>();

  function onScroll(event: Event) {
    const scroller = event.target === doc ? doc.scrollingElement : event.target;
    if (!(scroller instanceof Element)) return;

    // Each viewport owns its deadline, including scroll events from nested panes.
    const previous = pending.get(scroller);
    if (previous === undefined) scroller.setAttribute(activityAttribute, '');
    else clearTimeout(previous);
    pending.set(scroller, setTimeout(() => {
      pending.delete(scroller);
      scroller.removeAttribute(activityAttribute);
    }, idleDelayMs));
  }

  doc.addEventListener('scroll', onScroll, { capture: true, passive: true });
  return () => {
    doc.removeEventListener('scroll', onScroll, true);
    for (const [scroller, timer] of pending) {
      clearTimeout(timer);
      scroller.removeAttribute(activityAttribute);
    }
    pending.clear();
  };
}
