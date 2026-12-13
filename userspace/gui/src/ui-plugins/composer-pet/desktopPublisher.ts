import type { UiLanguage } from '../../i18n';
import { sameActivity, type PetActivity } from './activity';
import type { BuiltinPet, petChoices } from './catalog';

type Appearance = PetActivity & { id: BuiltinPet; size: number; language: UiLanguage; choices: ReturnType<typeof petChoices> };
type Configure = (appearance: Appearance | null, onFailure: (reason: string) => void) => Promise<void>;

const configureNativePet: Configure = async (appearance, onFailure) => {
  const core = window.__TAURI__?.core;
  if (!core?.invoke || !core.Channel) throw new Error('pet_bridge_unavailable');
  await core.invoke('achbit_desktop_pet', { appearance, onFailure: new core.Channel<string>(onFailure) });
};

/** Creation and teardown are serial, but readiness can fail before or after the creation reply. */
export function createDesktopPetPublisher(report: (error: string | null) => void, configure: Configure = configureNativePet) {
  let pending = Promise.resolve();
  let published: Appearance | null | undefined;
  let generation = 0;
  return (appearance: Appearance | null, superseded: () => boolean = () => false) => {
    pending = pending.then(async () => {
      if (superseded()) return;
      if (published === appearance || (published && appearance && published.id === appearance.id && published.size === appearance.size
        && published.language === appearance.language && published.choices === appearance.choices
        && sameActivity(published, appearance))) return;
      const request = ++generation;
      const failed = (reason: string) => {
        if (request !== generation) return;
        generation++;
        published = undefined;
        report(reason);
      };
      try {
        await configure(appearance, failed);
        if (request !== generation) return;
        published = appearance;
        report(null);
      } catch (error) {
        failed(error instanceof Error ? error.message : String(error));
      }
    });
    return pending;
  };
}
