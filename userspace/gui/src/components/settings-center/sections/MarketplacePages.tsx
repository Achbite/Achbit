import { t, type UiLanguage } from '../../../i18n';
import { Button } from '../../../ui-components';

export default function MarketplacePages({ language, page, total, changePage }: {
  language: UiLanguage;
  page: number;
  total: number;
  changePage(page: number): void;
}) {
  if (total <= 1) return null;
  return <nav className="plugin-market__pages" aria-label={t(language, 'settings.plugins.market.pages')}>
    <Button size="compact" variant="secondary" disabled={page <= 1} onClick={() => changePage(page - 1)}>{t(language, 'settings.plugins.market.previous')}</Button>
    <span aria-live="polite">{t(language, 'settings.plugins.market.page', { current: page, total })}</span>
    <Button size="compact" variant="secondary" disabled={page >= total} onClick={() => changePage(page + 1)}>{t(language, 'settings.plugins.market.nextPage')}</Button>
  </nav>;
}
