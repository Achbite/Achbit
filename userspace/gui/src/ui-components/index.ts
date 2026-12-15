import { ContextMenu } from './ContextMenu';
import { Button } from './Button';
import { SearchField } from './SearchField';
import { RadioSegment, SegmentedControl } from './SegmentedControl';
import { IconButton } from './IconButton';
import { CloseButton } from './CloseButton';
import { PanelHeader } from './PanelHeader';
import { DisclosureSummary } from './DisclosureSummary';
import ModalDialog from './ModalDialog';
import ToggleSwitch from './ToggleSwitch';
import NativeSelect from './NativeSelect';
import ResizeHandle from './ResizeHandle';
import UiIcon from '../icons/registry';

/** Static implementation catalog, not another plugin runtime or state store.
 * Register once here; consumers import the named exports below. Component identities
 * remain unchanged, so registration never adds wrappers or resets mounted state.
 */
export const UI_COMPONENTS = Object.freeze({
  ContextMenu: { family: 'menu', component: ContextMenu, purpose: 'Viewport-positioned pointer menu with shared dismissal and keyboard navigation.' },
  Button: { family: 'action', component: Button, purpose: 'Native action with shared sizes and visual variants.' },
  SegmentedControl: { family: 'input', component: SegmentedControl, purpose: 'Named group of related compact choices.' },
  RadioSegment: { family: 'input', component: RadioSegment, purpose: 'Labelled native radio option in a segmented control.' },
  IconButton: { family: 'action', component: IconButton, base: 'Button', purpose: 'Named icon-only action.' },
  CloseButton: { family: 'action', component: CloseButton, base: 'IconButton', purpose: 'Owner-controlled close action.' },
  PanelHeader: { family: 'layout', component: PanelHeader, purpose: 'Panel title and trailing controls.' },
  DisclosureSummary: { family: 'disclosure', component: DisclosureSummary, purpose: 'Native content disclosure with a shared chevron; details owns expansion.' },
  ModalDialog: { family: 'dialog', component: ModalDialog, purpose: 'Native modal layer, optional initial focus, focus return and dismissal.' },
  ToggleSwitch: { family: 'input', component: ToggleSwitch, purpose: 'Native checkbox with switch semantics.' },
  SearchField: { family: 'input', component: SearchField, purpose: 'Search or filter with an icon and a named input.' },
  NativeSelect: { family: 'input', component: NativeSelect, purpose: 'Native picker and pointer-focus completion.' },
  ResizeHandle: { family: 'layout', component: ResizeHandle, purpose: 'Shared pointer and keyboard pane resizing.' },
  UiIcon: { family: 'icon', component: UiIcon, purpose: 'Registered application glyphs.' },
} as const);

export type UiComponentName = keyof typeof UI_COMPONENTS;
export { ContextMenu, Button, SegmentedControl, RadioSegment, IconButton, CloseButton, PanelHeader, DisclosureSummary, ModalDialog, ToggleSwitch, SearchField, NativeSelect, ResizeHandle, UiIcon };
export type { ButtonProps, ButtonVariant, ControlSize } from './Button';
export type { IconButtonProps } from './IconButton';
export type { CloseButtonProps } from './CloseButton';
export type { PanelHeaderProps } from './PanelHeader';
export type { DisclosureSummaryProps } from './DisclosureSummary';
export type { UiIconName, UiIconProps } from '../icons/registry';
export { UI_ICON_NAMES, UI_ICON_ROLES } from '../icons/registry';
export { UI_REGION_SLOTS } from '../ui-plugins/slots';
