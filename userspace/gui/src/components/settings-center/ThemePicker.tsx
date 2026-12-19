import type { GuiAccentColor, GuiResolvedTheme } from '../../theme/achbitGuiTheme';
import { paletteColor, type PaletteOverrides } from '../../theme/palette';
import { AppearancePicker, type AppearanceChoice, type AppearancePickerProps } from './AppearancePicker';

export interface ThemeChoice extends AppearanceChoice { colors: PaletteOverrides }

export function ThemeBadge({ colors, mode, accent }: { colors: PaletteOverrides; mode: GuiResolvedTheme; accent: GuiAccentColor }) {
  return <span className="theme-picker__badge" aria-hidden="true" style={{
    background: paletteColor(colors, mode, 'background', accent),
    color: paletteColor(colors, mode, 'accent', accent),
    borderColor: paletteColor(colors, mode, 'border-strong', accent),
  }}>Aa</span>;
}

export default function ThemePicker({ mode, accent, ...props }: AppearancePickerProps<ThemeChoice> & {
  mode: GuiResolvedTheme; accent: GuiAccentColor;
}) {
  return <AppearancePicker {...props} badge={choice => <ThemeBadge colors={choice.colors} mode={mode} accent={accent} />} />;
}
