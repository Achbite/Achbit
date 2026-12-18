import { useEffect, useId, useRef, type ReactNode } from 'react';
import { useAppearancePopover } from './useAppearancePopover';
import { UiIcon } from '../../ui-components';
import type { GuiAccentColor, GuiResolvedTheme } from '../../theme/achbitGuiTheme';
import { paletteColor, type PaletteOverrides } from '../../theme/palette';
import { nextEnabledIndex } from '../shared/keyboardNavigation';
import { captureFocusReturn, returnInteractionFocus, useInteractionFocus, type FocusReturn } from '../shared/interactionFocus';

interface AppearanceChoice { id: string; name: string }
export interface ThemeChoice extends AppearanceChoice { colors: PaletteOverrides }
interface PickerProps<T extends AppearanceChoice> {
  label: string; choices: T[]; selected: string | null; disabled: boolean; onSelect: (id: T['id']) => void;
}
export function ThemeBadge({ colors, mode, accent }: { colors: PaletteOverrides; mode: GuiResolvedTheme; accent: GuiAccentColor }) {
  return <span className="theme-picker__badge" aria-hidden="true" style={{
    background: paletteColor(colors, mode, 'background', accent),
    color: paletteColor(colors, mode, 'accent', accent),
    borderColor: paletteColor(colors, mode, 'border-strong', accent),
  }}>Aa</span>;
}

export default function ThemePicker({ mode, accent, ...props }: PickerProps<ThemeChoice> & {
  mode: GuiResolvedTheme; accent: GuiAccentColor;
}) {
  return <AppearancePicker {...props} badge={choice => <ThemeBadge colors={choice.colors} mode={mode} accent={accent} />} />;
}

export function FontPicker(props: PickerProps<AppearanceChoice>) {
  return <AppearancePicker {...props} />;
}

export function AppearancePicker<T extends AppearanceChoice>({ label, choices, selected, disabled, onSelect, badge, actions, bothAxes }:
  PickerProps<T> & { badge?: (choice: T) => ReactNode; bothAxes?: boolean;
    actions?: { open: Record<string, string>; select: (id: T['id']) => Record<string, string> } }) {
  const { root, trigger, menu, open, setOpen } = useAppearancePopover(!!badge);
  const options = useRef<Array<HTMLButtonElement | null>>([]);
  const interaction = useInteractionFocus();
  const origin = useRef<FocusReturn | null>(null);
  const keyboardOpen = useRef(false);
  const restoreFocus = useRef<boolean | null>(null);
  const id = useId();
  const currentIndex = choices.findIndex(choice => choice.id === selected);
  const current = choices[currentIndex];
  useEffect(() => {
    if (!open) return;
    const currentOption = options.current[Math.max(0, currentIndex)];
    if (keyboardOpen.current) currentOption?.focus();
    else if (!badge) currentOption?.scrollIntoView({ block: 'nearest' });
  }, [open]);
  useEffect(() => {
    if (!open && !disabled && restoreFocus.current !== null && origin.current) {
      returnInteractionFocus(origin.current, restoreFocus.current);
      restoreFocus.current = null;
    }
  }, [open, disabled]);
  const expand = (keyboard: boolean) => {
    origin.current = interaction ? interaction.capture(trigger.current) : captureFocusReturn(trigger.current);
    keyboardOpen.current = keyboard;
    if (open && keyboard) options.current[Math.max(0, currentIndex)]?.focus();
    else setOpen(true);
  };
  const close = (keyboard = interaction?.keyboard ?? keyboardOpen.current) => {
    restoreFocus.current = keyboard;
    setOpen(false);
  };
  const className = badge ? 'theme-picker' : 'font-picker';
  return <div className={className} ref={root} onKeyDown={(event) => {
    if (open && event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(); }
  }}>
    <span id={`${id}-label`} hidden={!badge}>{label}</span>
    <button type="button" className={`${className}__trigger`} ref={trigger} disabled={disabled} {...actions?.open}
      aria-labelledby={`${id}-label ${id}-value`} aria-haspopup="listbox" aria-expanded={open} aria-controls={open ? id : undefined}
      onClick={event => { if (open) close(event.detail === 0); else expand(event.detail === 0); }} onKeyDown={(event) => {
        if (['ArrowDown', 'ArrowUp'].includes(event.key)) { event.preventDefault(); expand(true); }
      }}>
      {current && badge?.(current)}<span id={`${id}-value`}>{current?.name ?? label}</span><UiIcon name="chevronDown" size={14} />
    </button>
    {open && <div ref={menu} popover="manual" className={`${className}__menu`} id={id} role="listbox" aria-labelledby={`${id}-label`} data-native-overlay
      onKeyDown={(event) => {
        if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key) &&
          !(bothAxes && ['ArrowLeft', 'ArrowRight'].includes(event.key))) return;
        event.preventDefault();
        const index = nextEnabledIndex(choices.map(() => true), options.current.indexOf(document.activeElement as HTMLButtonElement), event.key);
        options.current[index]?.focus();
      }}>
      {choices.map((choice, index) => <button key={choice.id} type="button" role="option" aria-selected={selected === choice.id} data-choice={choice.id} {...actions?.select(choice.id)}
        tabIndex={-1} ref={(element) => { options.current[index] = element; }} onClick={event => { onSelect(choice.id); close(event.detail === 0); }}>
        {badge?.(choice)}<span>{choice.name}</span>
        {selected === choice.id && <UiIcon name="check" size={16} />}
      </button>)}
    </div>}
  </div>;
}
