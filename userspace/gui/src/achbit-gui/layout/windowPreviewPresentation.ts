import { t, type UiLanguage } from '../../i18n';
import type { ComputerPreview, PreviewSource, PreviewWindowTarget } from '../../services/computerPreview';

export const windowPreviewLabels = (language: UiLanguage) => ({
  title: t(language, 'preview.window.title'),
  desktop: t(language, 'preview.window.desktop'),
  browser: t(language, 'preview.window.browser'),
  close: t(language, 'preview.window.close'),
  open: t(language, 'preview.window.open'),
  expand: t(language, 'preview.window.expand'),
  fold: t(language, 'preview.window.fold'),
  restore: t(language, 'preview.window.restore'),
  active: t(language, 'preview.window.active'),
  hasFrame: t(language, 'preview.window.hasFrame'),
  noFrame: t(language, 'preview.window.noFrame'),
  accessibility: t(language, 'preview.window.accessibility'),
  starting: t(language, 'preview.window.starting'),
  updating: t(language, 'preview.window.updating'),
  stopping: t(language, 'preview.window.stopping'),
  stopped: t(language, 'preview.window.stopped'),
  inactive: t(language, 'preview.window.inactive'),
  closed: t(language, 'preview.window.closed'),
  failed: t(language, 'preview.window.failed'),
  frameIssue: t(language, 'preview.window.frameIssue'),
  windowIssue: t(language, 'preview.window.windowIssue'),
  sourceNote: t(language, 'preview.window.sourceNote'),
  openIssue: t(language, 'preview.window.openIssue'),
  opening: t(language, 'preview.window.opening'),
  details: t(language, 'preview.window.details'),
});

export type WindowView = ComputerPreview<PreviewWindowTarget>;
export interface PreviewIssue { lane: 'open' | 'frame' | 'source'; label: string; detail: string }

/** Pixels, source metadata, and a request to raise a window are independent facts. A native error string is not a permission verdict. */
export function presentWindow(view: WindowView, language: UiLanguage, activationError?: string, sourceHint?: PreviewSource) {
  const l = windowPreviewLabels(language), target = view.target;
  const browser = target ? 'previewId' in target : sourceHint === 'browser';
  const title = target ? target.title || ('url' in target ? target.url : target.app) || l.title : l.title;
  const issues: PreviewIssue[] = [];
  if (activationError) issues.push({ lane: 'open', label: l.openIssue, detail: activationError });
  if (view.frameError) issues.push({ lane: 'frame', label: l.frameIssue, detail: view.frameError });
  if (view.reason) issues.push({ lane: 'source', label: /\bAXWindows\b/.test(view.reason) ? l.windowIssue : view.state === 'failed' ? l.failed : l.sourceNote, detail: view.reason });
  const states: Record<string,string> = { starting:l.starting, updating:l.updating, stopping:l.stopping, stopped:l.stopped, closed:l.closed, inactive:l.inactive, accessibility:l.accessibility, failed:l.failed };
  const state = view.state === 'active'
    ? view.frame ? issues.length ? l.hasFrame : l.active : view.frameError ? l.frameIssue : l.noFrame
    : states[view.state] ?? view.state;
  return { title, source: browser ? l.browser : l.desktop, browser, state, issues };
}
