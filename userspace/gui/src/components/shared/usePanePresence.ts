import { useLayoutEffect, useRef, useState } from 'react';

/** Keep only the outgoing pane's layout until its own opacity transition ends. */
export function usePanePresence<T extends HTMLElement>(mode: string | null, owner: string | null) {
  const ref = useRef<T>(null);
  const [last, setLast] = useState(() => mode ? { owner, mode } : null);
  const displayed = mode ?? (last?.owner === owner ? last.mode : null);
  useLayoutEffect(() => {
    if (mode) {
      if (last?.mode !== mode || last.owner !== owner) setLast({ owner, mode });
      return;
    }
    if (!last) return;
    const leaving = last.owner === owner && ref.current?.getAnimations().find(
      animation => 'transitionProperty' in animation && animation.transitionProperty === 'opacity',
    );
    if (!leaving) { setLast(null); return; }
    let current = true;
    const finish = () => { if (current) setLast(null); };
    void leaving.finished.then(finish, finish);
    return () => { current = false; };
  }, [mode, owner, last]);
  return { ref, displayed, leaving: !mode && displayed !== null };
}
