import { useRef, useState, type FocusEvent, type KeyboardEvent } from 'react';
import type { UsageReport } from '@achbit/protocol';

/** Both plots are one Tab stop. Keep the cursor independent from pointer previews. */
export function useUsageNavigation({ buckets, totals }: UsageReport, inspect: (index: number, bar: HTMLButtonElement) => void) {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const [cursor, setCursor] = useState(0);
  const select = (index: number, button: HTMLButtonElement) => {
    setCursor(index);
    inspect(index, button);
  };

  return (index: number) => ({
    'data-usage-start': buckets[index].start,
    ref: (button: HTMLButtonElement | null) => { buttons.current[index] = button; },
    tabIndex: totals.calls && index === Math.min(cursor, buckets.length - 1) ? 0 : -1,
    onFocus(event: FocusEvent<HTMLButtonElement>) {
      if (event.currentTarget.matches(':focus-visible')) select(index, event.currentTarget);
    },
    onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
      const last = buckets.length - 1;
      const next = { ArrowLeft: Math.max(0, index - 1), ArrowRight: Math.min(last, index + 1), Home: 0, End: last }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      if (next === index) select(index, event.currentTarget);
      else buttons.current[next]?.focus({ preventScroll: true });
    },
  });
}
