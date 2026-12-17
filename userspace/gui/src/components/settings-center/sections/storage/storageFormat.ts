import { t } from '../../../../i18n';
export function bytes(value: number) {
  if (!Number.isFinite(value)) return '—';
  if (value < 1024) return value + ' B';
  const i = Math.min(Math.floor(Math.log(value) / Math.log(1024)), 4);
  return Number((value / 1024 ** i).toFixed(1)) + ' ' + ['', 'KB', 'MB', 'GB', 'TB'][i];
}
export function failure(reason: unknown, chinese: boolean) {
  const language = chinese ? 'zh-CN' : 'en-US';
  const message = reason instanceof Error ? reason.message : String(reason);
  if (message.includes('storage_cache_cleanup_unconfirmed')) return t(language, 'settings.storageFormat.releasePending');
  if (message.includes('storage_cache_in_use')) return t(language, 'settings.storageFormat.tasksRunning');
  if (message.includes('storage_cache_preview_changed')) return t(language, 'settings.storageFormat.cacheChanged');
  if (message.includes('storage_session_active')) return t(language, 'settings.storageFormat.activeRun');
  if (message.includes('storage_inactive_preview_changed')) return t(language, 'settings.storageFormat.activityChanged');
  if (message.includes('storage_scan_in_progress')) return t(language, 'settings.storageFormat.scanBusy');
  return message;
}
