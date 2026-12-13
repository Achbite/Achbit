import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from 'react';
import type { UiLanguage } from '../../i18n';
import { supportsDesktopPet } from '../../services/hostTarget';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { useSessionStatuses } from '../../state/useSessionStatuses';
import { useSettingsStore } from '../../state/settingsStore';
import { useUiPlugins } from '../UiPlugins';
import { isBuiltinPet, petChoices, PET_SETTING } from './catalog';
import { petActivity, sameActivity } from './activity';
import { observeTyping } from './typing';

const DesktopPet = createContext(false);
export const useDesktopPet = () => useContext(DesktopPet);

// The workbench owns one window, even when the editor is collapsed or the
// current conversation is replaced. An embedded browser never creates one.
export function DesktopPetProvider({ children, language }: { children: ReactNode; language: UiLanguage }) {
  return supportsDesktopPet() ? <NativePet language={language}>{children}</NativePet> : children;
}

function NativePet({ children, language }: { children: ReactNode; language: UiLanguage }) {
  const selected = useSettingsStore(state => state.effectiveSettings[PET_SETTING]);
  const id = isBuiltinPet(selected) ? selected : null;
  const catalog = useLocalAgentStore(state => id ? state.catalog : null);
  const statuses = useSessionStatuses(!!id);
  const { entries } = useUiPlugins();
  const choices = useMemo(() => petChoices(language, entries), [language, entries]);
  const [failed, setFailed] = useState(false);
  const pending = useRef(Promise.resolve());
  const appearance = useMemo(() => id ? { id, language, choices, ...petActivity(catalog, statuses, language) } : null,
    [id, language, choices, catalog, statuses]);
  const published = useRef<typeof appearance | undefined>(undefined);

  useEffect(() => {
    let disposed = false;
    // Serialize creation and teardown, coalescing snapshots superseded while
    // the OS creates a window. Null also clears a pet after a GUI reload.
    pending.current = pending.current.then(async () => {
      if (disposed) return;
      const previous = published.current;
      if (previous === appearance || (previous && appearance && previous.id === appearance.id
        && previous.language === appearance.language && previous.choices === appearance.choices
        && sameActivity(previous, appearance))) {
        setFailed(false);
        return;
      }
      await window.__TAURI__!.core!.invoke!('achbit_desktop_pet', { appearance });
      published.current = appearance;
      if (!disposed) setFailed(false);
    }).catch(error => {
      published.current = undefined;
      console.error('Desktop pet window failed', error);
      if (!disposed) setFailed(true);
    });
    return () => { disposed = true; };
  }, [appearance]);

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
