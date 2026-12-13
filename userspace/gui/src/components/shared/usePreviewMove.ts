import { useEffect, useRef, type PointerEvent as ReactPointerEvent } from 'react';

export type PreviewPoint = { left: number; top: number };
type Pointer = ReactPointerEvent<HTMLElement>;
type Gesture = PreviewPoint & { id: number; x: number; y: number; handle: HTMLElement };

/** Use pointer capture and a small motion threshold so both click and drag work on the same control. */
export function usePreviewMove(getPosition: () => PreviewPoint | null, onMove: (point: PreviewPoint) => void) {
  const drag = useRef<Gesture | null>(null);
  const moved = useRef(false);

  useEffect(() => () => {
    const active = drag.current;
    drag.current = null;
    if (active?.handle.hasPointerCapture(active.id)) active.handle.releasePointerCapture(active.id);
  }, []);

  function end(event: Pointer, cancel = false) {
    const active = drag.current;
    if (active?.id !== event.pointerId) return;
    drag.current = null;
    if (cancel) moved.current = true;
    delete active.handle.dataset.dragging;
    if (active.handle.hasPointerCapture(active.id)) active.handle.releasePointerCapture(active.id);
  }

  return {
    moved,
    handlers: {
      onPointerDown(event: Pointer) {
        if (event.button !== 0 || !event.isPrimary) return;
        moved.current = false;
        const point = getPosition();
        if (!point) return;
        // DOMRect exposes coordinates via prototype getters, so copy the values explicitly.
        drag.current = {
          left: point.left, top: point.top, id: event.pointerId,
          x: event.clientX, y: event.clientY, handle: event.currentTarget,
        };
        event.currentTarget.setPointerCapture(event.pointerId);
      },
      onPointerMove(event: Pointer) {
        const active = drag.current;
        if (!active || active.id !== event.pointerId) return;
        const dx = event.clientX - active.x, dy = event.clientY - active.y;
        if (!moved.current && Math.hypot(dx, dy) < 4) return;
        moved.current = true;
        event.preventDefault();
        active.handle.dataset.dragging = 'true';
        onMove({ left: active.left + dx, top: active.top + dy });
      },
      onPointerUp: (event: Pointer) => end(event),
      onPointerCancel: (event: Pointer) => end(event, true),
      onLostPointerCapture: (event: Pointer) => end(event, true),
    },
  };
}
