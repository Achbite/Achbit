import { useLayoutEffect, useState, useSyncExternalStore } from 'react';
import { restoredInterfaceView, useInterfaceReloadView } from '../../services/interfaceReload';

const drawerQuery = '(max-width: 744px)';
const compactQuery = '(max-width: 989px)';
function size() {
  return window.matchMedia(drawerQuery).matches ? 'drawer' : window.matchMedia(compactQuery).matches ? 'compact' : 'wide';
}
function subscribe(notify: () => void) {
  const queries = [drawerQuery, compactQuery].map(query => window.matchMedia(query));
  queries.forEach(query => query.addEventListener('change', notify));
  return () => queries.forEach(query => query.removeEventListener('change', notify));
}

/** A narrow window borrows the directory as a drawer; it never overwrites the desktop width or choice. */
export function useNavigationRail() {
  const layout = useSyncExternalStore(subscribe, size, () => 'wide');
  const [requested, setRequested] = useState(() => restoredInterfaceView<boolean | null>('navigationCollapsed', null));
  const [open, setOpen] = useState(false);
  useInterfaceReloadView('navigationCollapsed', requested);
  useLayoutEffect(() => { if (layout !== 'drawer') setOpen(false); }, [layout]);
  const narrow = layout === 'drawer';
  const collapsed = narrow ? !open : requested ?? layout === 'compact';
  return { collapsed, drawer: narrow && open, narrow,
    toggle: () => { if (narrow) setOpen(!open); else setRequested(!collapsed); },
    closeDrawer: () => setOpen(false),
  };
}
