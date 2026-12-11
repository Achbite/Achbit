import { useId, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { Button, CloseButton, IconButton, SegmentedControl, NativeSelect, ToggleSwitch, UiIcon } from '../../ui-components';
import type { useUiOwner } from '../../ui-ownership/useUiOwner';
import { focusOpenedPanel, returnFocusTo, useInteractionFocus } from '../shared/interactionFocus';
import { useDismissibleLayer } from '../shared/useDismissibleLayer';
import { useViewportBounds } from '../shared/useViewportBounds';
import { initialPreviewView, type PreviewControl, type PreviewDesign, type PreviewValue } from './previewDesign';
import './previewDesignDock.css';

type Owner = ReturnType<typeof useUiOwner>;
export type PreviewPanel = 'pages' | 'tweaks' | null;

function DesignField({ field, value, change, identity }: { field: PreviewControl; value: PreviewValue;
  change(value: PreviewValue): void; identity: Owner }) {
  const id = useId(), label = <label htmlFor={id}>{field.label}</label>;
  const target = { controlId: field.id };
  if (field.type === 'range') return <div className="preview-design__field"><div>{label}<output htmlFor={id}>{value}</output></div>
    <input {...identity.action('adjust', 'type', target)} id={id} type="range" min={field.min} max={field.max} step={field.step}
      value={Number(value)} onChange={event => change(event.currentTarget.valueAsNumber)} /></div>;
  if (field.type === 'choice' && field.options.length <= 3) return <div className="preview-design__field"><span id={id}>{field.label}</span>
    <SegmentedControl className="preview-design__segments" aria-labelledby={id}>{field.options.map(option => <Button key={option} size="compact"
      {...identity.action('choose', 'click', { ...target, option })} aria-pressed={value === option} onClick={() => change(option)}>{option}</Button>)}</SegmentedControl></div>;
  return <div className="preview-design__field preview-design__field--row">{label}{field.type === 'toggle'
    ? <ToggleSwitch {...identity.action('adjust', 'click', target)} id={id} checked={value === true} onChange={event => change(event.currentTarget.checked)} />
    : field.type === 'color' ? <input {...identity.action('adjust', 'type', target)} id={id} type="color" value={String(value)} onChange={event => change(event.currentTarget.value)} />
      : <NativeSelect {...identity.action('adjust', 'select', target)} id={id} value={String(value)} onChange={event => change(event.currentTarget.value)}>
        {field.options.map(option => <option key={option}>{option}</option>)}</NativeSelect>}</div>;
}

/** One view per placement. Source inspection hides, but does not remount, this owner or its frame. */
export function PreviewDesignDock({ design, frame, visible, language, identity, panel, setPanel, retain }: {
  design: PreviewDesign; frame: RefObject<HTMLIFrameElement | null>; visible: boolean; language: UiLanguage; identity: Owner;
  panel: PreviewPanel; setPanel(value: PreviewPanel): void; retain(): void;
}) {
  const [view, setView] = useState(() => initialPreviewView(design));
  const pages = design.pages, index = pages.findIndex(p => p.id === view.page);
  const names = (key: string) => t(language, 'preview.design.' + key);
  const id = useId(), pop = useRef<HTMLDivElement>(null), contents = useRef<HTMLButtonElement>(null), tweaks = useRef<HTMLButtonElement>(null);
  const caller = panel === 'pages' ? contents : tweaks, interaction = useInteractionFocus();
  const open = visible && panel !== null;
  useDismissibleLayer({ open, roots: [caller, pop], trigger: caller, onDismiss: () => setPanel(null) });
  useViewportBounds(pop, open);
  useLayoutEffect(() => {
    const node = pop.current;
    if (open && node) focusOpenedPanel(node, node.querySelector<HTMLElement>('[aria-current="page"],input,select') ?? node.querySelector('button'), interaction);
  }, [panel, open, interaction]);
  useLayoutEffect(() => {
    frame.current?.contentWindow?.postMessage({ type: 'achbit:preview-view', page: view.page, values: view.values }, '*');
  }, [frame, view]);
  const finish = () => { setPanel(null); returnFocusTo(caller.current, interaction, pop.current); };
  const go = (next: number) => {
    if (!pages[next]) return;
    setView(old => ({ ...old, page: pages[next].id })); retain();
    if (panel === 'pages') finish();
  };
  const toggle = (next: PreviewPanel) => { setPanel(panel === next ? null : next); retain(); };
  if (pages.length < 2 && !design.controls.length) return null;
  return <footer className="preview-design" hidden={!visible} aria-label={names('tools')}>
    {pages.length > 1 && (design.navigation === 'segments' ? <SegmentedControl className="preview-design__nav preview-design__segments" aria-label={names('scenes')}>
      {pages.map((p, i) => <Button {...identity.action('scene', 'click', { pageId: p.id })} size="compact" key={p.id} aria-pressed={i === index} onClick={() => go(i)}>{p.label}</Button>)}
    </SegmentedControl> : <nav className="preview-design__nav" aria-label={names('scenes')}>
      <IconButton {...identity.action('previous', 'click')} size="compact" icon="chevronLeft" aria-label={names('previous')} disabled={index <= 0} onClick={() => go(index - 1)} />
      <Button {...identity.action('contents', 'click')} ref={contents} size="compact" className="preview-design__current"
        aria-label={`${names('contents')}: ${index + 1} / ${pages.length} · ${pages[index]?.label}`} title={names('contents')}
        aria-expanded={panel === 'pages'} aria-controls={panel === 'pages' ? id : undefined} onClick={() => toggle('pages')}>
        <span className="preview-design__counter" aria-live="polite" aria-atomic="true">{index + 1} / {pages.length}</span><strong>{pages[index]?.label}</strong><UiIcon name="chevronDown" size={12} />
      </Button>
      <IconButton {...identity.action('next', 'click')} size="compact" icon="chevronRight" aria-label={names('next')} disabled={index === pages.length - 1} onClick={() => go(index + 1)} />
    </nav>)}
    {!!design.controls.length && <div className="preview-design__tweak"><IconButton {...identity.action('tweaks', 'click')} ref={tweaks} icon="adjustments"
      aria-label={names('tweaks')} aria-expanded={panel === 'tweaks'} aria-controls={panel === 'tweaks' ? id : undefined} onClick={() => toggle('tweaks')} /></div>}
    {open && <div ref={pop} id={id} tabIndex={-1} role="dialog" aria-label={names(panel === 'pages' ? 'contents' : 'tweaks')}
      data-native-overlay="" className={'preview-design__panel preview-design__panel--' + panel}>
      <header><strong>{names(panel === 'pages' ? 'contents' : 'tweaks')}</strong>
        {panel === 'tweaks' && <IconButton {...identity.action('reset-tweaks', 'click')} icon="refresh" size="compact" aria-label={names('reset')}
          disabled={design.controls.every(c => view.values[c.id] === c.default)} onClick={() => { setView(old => ({ ...old, values: initialPreviewView(design).values })); retain(); }} />}
        <CloseButton size="compact" aria-label={names('close')} onClick={finish} /></header>
      {panel === 'tweaks' && pages[index] && <div className="preview-design__context">{pages[index].label}</div>}
      {panel === 'pages' ? <div className="preview-design__contents">{pages.map((p, i) => <Button key={p.id} {...identity.action('scene', 'click', { pageId: p.id })}
        size="compact" aria-current={i === index ? 'page' : undefined} onClick={() => go(i)}><small>{String(i + 1).padStart(2, '0')}</small>{p.label}</Button>)}</div>
        : design.controls.map(field => <DesignField key={field.id} field={field} value={view.values[field.id]} identity={identity}
          change={value => { setView(old => ({ ...old, values: { ...old.values, [field.id]: value } })); retain(); }} />)}
    </div>}
  </footer>;
}
