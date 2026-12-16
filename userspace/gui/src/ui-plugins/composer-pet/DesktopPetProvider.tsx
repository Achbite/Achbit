import { usePetQuickMessage } from './usePetQuickMessage';
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode, type RefObject } from 'react';
import type { UiLanguage } from '../../i18n';
import { supportsDesktopPet } from '../../services/hostTarget';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { selectPetSize, useSettingsStore } from '../../state/settingsStore';
import { useUiPlugins } from '../UiPlugins';
import { isBuiltinPet, petChoices, PET_SETTING } from './catalog';
import { petActivity } from './activity';
import { createDesktopPetPublisher } from './desktopPublisher';
import { observeTyping } from './typing';

const DesktopPet = createContext(false);
export const useDesktopPet = () => useContext(DesktopPet);

// The workbench owns one window, even when the editor is collapsed or the
// current conversation is replaced. An embedded browser never creates one.
export function DesktopPetProvider({ children, language }: { children: ReactNode; language: UiLanguage }) {
  return supportsDesktopPet() ? <NativePet language={language}>{children}</NativePet> : children;
}

function NativePet({ children, language }: { children: ReactNode; language: UiLanguage }) {
  const size = useSettingsStore(selectPetSize);
  const selected = useSettingsStore(state => state.effectiveSettings[PET_SETTING]);
  const id = isBuiltinPet(selected) ? selected : null;
  usePetQuickMessage(!!id);
  const catalog = useLocalAgentStore(state => id ? state.catalog : null);
  const statuses = useSessionStatuses(!!id);
  const { entries } = useUiPlugins();
  const choices = useMemo(() => petChoices(language, entries), [language, entries]);
  const [failed, setFailed] = useState(false);
  const publish = useMemo(() => createDesktopPetPublisher(error => {
    if (error !== null) console.error('Desktop pet window failed', error);
    setFailed(error !== null);
  }), []);
  const appearance = useMemo(() => id ? { id, size, language, choices, ...petActivity(catalog, statuses, language) } : null,
    [id, size, language, choices, catalog, statuses]);

  useEffect(() => {
    let disposed = false;
    void publish(appearance, () => disposed);
    return () => { disposed = true; };
  }, [appearance, publish]);

  useEffect(() => {
    if (!id) return;
    let disposed = false;
    const subscription = window.__TAURI__!.event!.listen<string>('achbit:pet-select', ({ payload }) => {
      if (disposed || payload === id || (payload !== 'off' && !choices.some(choice => choice.value === payload))) return;
      void useSettingsStore.getState().patchUserSetting(PET_SETTING, payload).catch(error => console.error('Pet selection', error));
    }).catch(error => console.error('Pet menu', error));
    return () => { disposed = true; void subscription.then(stop => stop?.()); };
  }, [id, choices]);
  return <DesktopPet.Provider value={!failed}>{children}</DesktopPet.Provider>;
}

// Forward only input phases. Text, selection and IME data stay in the editor.
export function DesktopPetTyping({ editor }: { editor: RefObject<HTMLDivElement | null> }) {
  useEffect(() => {
    if (!editor.current) return;
    return observeTyping(editor.current, action => {
      void window.__TAURI__!.core!.invoke!('achbit_pet_typing', { action }).catch(error => console.error('Pet typing', error));
    });
  }, [editor]);
  return null;
}
