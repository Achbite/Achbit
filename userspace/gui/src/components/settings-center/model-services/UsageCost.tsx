import type { UsageTotals } from '@achbit/protocol';
import { formatUsageCost, useUsageCostDisplay } from '../../../ui-plugins/usageCost';
import { useModelLanguage } from './modelServiceSettings';

export function useMoneyFormatter() {
  const display = useUsageCostDisplay();
  const { language } = useModelLanguage();
  return (value: number | null | undefined) => formatUsageCost(value, display, language);
}
export function UsageCost({ totals }: { totals?: UsageTotals }) {
  const money = useMoneyFormatter();
  return <span>{money(totals?.estimatedCost)}</span>;
}
