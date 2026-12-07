import { t, type UiLanguage } from '../../i18n';
import AchbitShellIcon from '../shared/AchbitShellIcon';

export function JumpToLatest({ language, onClick }: {language: UiLanguage; onClick(): void}) {
  return <button type="button" className="local-agent__jump-latest" onClick={onClick}
    aria-label={t(language,'agent.jumpLatest')} title={t(language,'agent.jumpLatest')}><AchbitShellIcon name="chevronDown"/></button>;
}
