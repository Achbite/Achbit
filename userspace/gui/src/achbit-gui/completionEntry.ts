import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { installScrollbarActivity } from '../theme/scrollbarActivity';
import { installPaletteDefaults } from '../theme/palette';
import { applyCompletionAppearance } from '../theme/completionAppearance';
import CompletionReminderCard, { readCompletionNotice } from './CompletionReminderCard';
import '../theme/builtinFonts.css';
import './styles/achbitDesignTokens.css';
import './styles/completionReminder.css';

const params = new URLSearchParams(location.search);
installPaletteDefaults();
const stopScrollbarActivity = installScrollbarActivity(document);
import.meta.hot?.dispose(stopScrollbarActivity);

// WebKit can suspend its animation clock while the shell is still placing the window.
// Keep the finished check in hidden views and draw it once on the first presentation.
function endEntrance() {
  document.documentElement.removeAttribute('data-reminder-entrance');
  document.removeEventListener('visibilitychange', syncEntrance);
}
function syncEntrance() {
  const root = document.documentElement;
  if (document.visibilityState === 'visible') root.setAttribute('data-reminder-entrance', '');
  else if (root.hasAttribute('data-reminder-entrance')) endEntrance();
}
document.addEventListener('visibilitychange', syncEntrance);
syncEntrance();
import.meta.hot?.dispose(endEntrance);
applyCompletionAppearance(params.get('appearance'));
createRoot(document.getElementById('root')!).render(createElement(CompletionReminderCard, { notice: readCompletionNotice(params) }));
