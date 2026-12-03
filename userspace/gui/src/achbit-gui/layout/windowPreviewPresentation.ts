import type { UiLanguage } from '../../i18n';
import type { ComputerPreview, PreviewSource, PreviewWindowTarget } from '../../services/computerPreview';

const messages = {
  'zh-CN': {
    title: '操作预览', desktop: '桌面窗口', browser: '浏览器', close: '隐藏此浮窗', open: '前往窗口',
    expand: '展开预览', fold: '折叠预览', restore: '恢复预览', active: '实时画面', hasFrame: '画面可见', noFrame: '等待画面', accessibility: '仅辅助功能 · 无画面',
    starting: '正在连接', updating: '正在更新', stopping: '正在结束', stopped: '已结束', inactive: '目标未连接', closed: '窗口已关闭', failed: '预览不可用',
    frameIssue: '画面更新失败', windowIssue: '无法读取窗口信息', sourceNote: '来源状态', openIssue: '未能显示目标窗口', opening: '正在显示目标', details: '查看技术详情',
  },
  'en-US': {
    title: 'Operation preview', desktop: 'Desktop window', browser: 'Browser', close: 'Hide this preview', open: 'Show window',
    expand: 'Expand preview', fold: 'Fold preview', restore: 'Restore preview', active: 'Live frame', hasFrame: 'Frame available', noFrame: 'Waiting for a frame', accessibility: 'Accessibility only · no image',
    starting: 'Connecting', updating: 'Updating', stopping: 'Finishing', stopped: 'Finished', inactive: 'Target disconnected', closed: 'Window closed', failed: 'Preview unavailable',
    frameIssue: 'Frame update failed', windowIssue: 'Window information unavailable', sourceNote: 'Source status', openIssue: 'Could not show the target window', opening: 'Showing target', details: 'View technical details',
  },
};
export const windowPreviewLabels = (language: UiLanguage) => messages[language === 'zh-CN' ? 'zh-CN' : 'en-US'];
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
