import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import type { UiLanguage } from '../../i18n';
import { SideBySide } from '../../components/collaboration/TeamGraphRegion';
import { ResizeHandle } from '../../ui-components';
import { boundedPaneWidth } from '../../components/shared/paneGeometry';

const preferenceKey = 'achbit.gui.project-rail-width';

export function readProjectRailWidth(): number | null {
  try {
    const saved = Number(window.localStorage.getItem(preferenceKey));
    return Number.isFinite(saved) && saved > 0 ? saved : null;
  } catch { return null; }
}

export function projectRailGeometry(shellWidth: number, measuredWidth: number, preferred: number | null) {
  const max = Math.max(0, Math.floor(shellWidth - 360));
  const min = Math.min(240, max);
  return { min, max, width: preferred === null ? measuredWidth : boundedPaneWidth(preferred, min, max) };
}

export function ProjectRail({ language, children }: { language: UiLanguage; children: ReactNode }) {
  const panel = useRef<HTMLElement>(null);
  const [preferred, setPreferred] = useState(readProjectRailWidth);
  const [size, setSize] = useState<{ shell: number; panel: number } | null>(null);
  useLayoutEffect(() => {
    const rail = panel.current;
    const shell = rail?.closest('.achbit-gui-shell');
    if (!rail || !shell) return;
    const stacked = window.matchMedia('(max-width: 1120px)');
    const measure = () => {
      if (stacked.matches) { setSize(null); return; }
      const wide = shell.getBoundingClientRect().width;
      const actual = rail.getBoundingClientRect().width;
      setSize(previous => previous?.shell === wide && previous.panel === actual
        ? previous : { shell: wide, panel: actual });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(rail);
    observer.observe(shell);
    stacked.addEventListener('change', measure);
    return () => { observer.disconnect(); stacked.removeEventListener('change', measure); };
  }, []);

  const geometry = size && projectRailGeometry(size.shell, size.panel, preferred);
  const resized = preferred !== null && geometry !== null;
  const resize = (value: number) => {
    const width = Math.round(value);
    setPreferred(width);
    try { window.localStorage.setItem(preferenceKey, String(width)); } catch { /* Keep this view usable if storage is unavailable. */ }
  };
  return <aside ref={panel} className="achbit-gui-context-panel project-rail-expanded" data-resized={resized || undefined}
    style={resized ? { '--ac-project-rail-width': `${geometry.width}px` } as CSSProperties : undefined}>
    {geometry && <ResizeHandle className="project-rail-resize" direction={-1} value={geometry.width}
      min={geometry.min} max={geometry.max} step={16} onResize={resize}
      label={language === 'zh-CN' ? '调整项目协作面板宽度' : 'Resize project collaboration panel'} />}
    <SideBySide.Provider value={!!geometry}>{children}</SideBySide.Provider>
  </aside>;
}
