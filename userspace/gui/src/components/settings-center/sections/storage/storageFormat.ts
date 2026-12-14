export function bytes(value: number) {
  if (!Number.isFinite(value)) return '—';
  if (value < 1024) return value + ' B';
  const i = Math.min(Math.floor(Math.log(value) / Math.log(1024)), 4);
  return Number((value / 1024 ** i).toFixed(1)) + ' ' + ['', 'KB', 'MB', 'GB', 'TB'][i];
}
export function failure(reason: unknown, chinese: boolean) {
  const message = reason instanceof Error ? reason.message : String(reason);
  if (message.includes('storage_cache_cleanup_unconfirmed')) return chinese
    ? '尚未确认旧任务已释放资源，暂时无法清理缓存。'
    : 'Cannot clear the cache until resource release is confirmed for an earlier task.';
  if (message.includes('storage_cache_in_use')) return chinese ? '还有运行中的任务，请等任务结束后再清理缓存。' : 'Wait for running tasks to finish before clearing the cache.';
  if (message.includes('storage_cache_preview_changed')) return chinese ? '缓存内容已变化，请重新扫描后再查看。' : 'The cache changed. Scan again before reviewing.';
  if (message.includes('storage_session_active')) return chinese ? '对话仍在运行，结束后再归档。' : 'Finish the active turn before archiving this conversation.';
  if (message.includes('storage_inactive_preview_changed')) return chinese ? '对话状态已变化，清单已刷新。请重新查看后再决定是否删除。' : 'Chat activity changed. Review the refreshed list before deleting.';
  if (message.includes('storage_scan_in_progress')) return chinese ? '正在进行另一项扫描或清理，请稍后重试。' : 'Another scan or cleanup is in progress. Try again shortly.';
  return message;
}
