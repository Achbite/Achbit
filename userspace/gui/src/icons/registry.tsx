
/** Built-in UI glyphs: shared grid, optical weights and currentColor across every surface.
 * Change glyphs or semantic role mappings here; consumers never define SVG paths.
 * These are application vectors, not a dependency on platform SF Symbols fonts.
 */
export const UI_ICON_GLYPHS = {
  sidebar: <><rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/></>,
  link: <><path d="M9 7H7a5 5 0 0 0 0 10h2M15 7h2a5 5 0 0 1 0 10h-2M8 12h8"/></>,
  expand: <><path d="M14 4h6v6M20 4l-7 7M4 14v6h6M4 20l7-7"/></>,
  collapse: <><path d="M20 4l-7 7m0-6v6h6M4 20l7-7m-6 0h6v6"/></>,
  refresh: <><path d="M20 7v5h-5M19 12a7 7 0 1 0-1.5 5M20 12a8 8 0 0 0-2-6"/></>,
  network: <><path d="M3 8a14 14 0 0 1 18 0M6 12a9 9 0 0 1 12 0M9 16a4.5 4.5 0 0 1 6 0"/><circle cx="12" cy="20" r="1" fill="currentColor" stroke="none"/></>,
  code: <><path d="m8 7-5 5 5 5m8-10 5 5-5 5m-3-13-2 16"/></>,
  image: <><rect x="3" y="4" width="18" height="16" rx="3"/><circle cx="9" cy="9" r="1.5"/><path d="m4 18 5-5 3 3 4-5 5 5"/></>,
  download: <><path d="M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4"/></>,
  info: <><circle cx="12" cy="12" r="9"/><path d="M12 11v6"/><circle cx="12" cy="7" r="1" fill="currentColor" stroke="none"/></>,
  close: <><path d="m6 6 12 12M18 6 6 18" strokeWidth="2" /></>,
  terminal: <><rect x="3" y="4" width="18" height="16" rx="3" /><path d="m7 9 3 3-3 3M13 15h4" /></>,
  message: <path d="M20.5 11.3a8 8 0 0 1-8.3 8.1c-1.5 0-2.8-.3-4-.9l-4.3 1 1.1-4a7.8 7.8 0 0 1-1.1-4.2 8.3 8.3 0 0 1 16.6 0Z"/>,
  trash: <path d="M4 6.5h16M9 6.5V4h6v2.5M6 6.5l1 13h10l1-13M10 10v6m4-6v6"/>,
  compose: <><path d="M12 4H7a3.5 3.5 0 0 0-3.5 3.5V17A3.5 3.5 0 0 0 7 20.5h9.5A3.5 3.5 0 0 0 20 17v-4.7M18 3.6a1.95 1.95 0 0 1 2.7 2.8l-8.9 8.8-3.7.9.9-3.6Z"/></>,
  folder: <><path d="M2.5 8V6.5a2 2 0 0 1 2-2h4l2.4 2.4h8.4a2 2 0 0 1 2 2v8.5a2 2 0 0 1-2 2H4.5a2 2 0 0 1-2-2Z"/></>,
  browser: <><circle cx="12" cy="12" r="9"/><ellipse cx="12" cy="12" rx="4" ry="9"/><path d="M3 12h18"/></>,
  paperclip: <><path d="m8.4 12.8 6.9-6.9a3.25 3.25 0 0 1 4.6 4.6l-8.6 8.6a5 5 0 0 1-7.1-7.1l8.2-8.2" /><path d="m7.1 14.1 8.2-8.2" /></>,
  plus: <><path d="M12 5v14M5 12h14" strokeWidth="2" /></>,
  more: <><circle cx="5" cy="12" r="1" fill="currentColor" stroke="none" /><circle cx="12" cy="12" r="1" fill="currentColor" stroke="none" /><circle cx="19" cy="12" r="1" fill="currentColor" stroke="none" /></>,
  chevronRight: <><path d="m9 6 6 6-6 6" /></>,
  adjustments: <><path d="M3 7h9m5 0h4M3 17h3m5 0h10"/><circle cx="14.5" cy="7" r="2.5"/><circle cx="8.5" cy="17" r="2.5"/></>,
  chevronDown: <><path d="m6 9 6 6 6-6" /></>,
  settings: <><circle cx="12" cy="12" r="3.2" />
          <path d="M19.4 13.5a7.8 7.8 0 0 0 0-3l2-1.2-2-3.4-2.2 1a8.6 8.6 0 0 0-2.6-1.5L14.3 3h-4.6l-.4 2.4a8.6 8.6 0 0 0-2.6 1.5l-2.2-1-2 3.4 2 1.2a7.8 7.8 0 0 0 0 3l-2 1.2 2 3.4 2.2-1a8.6 8.6 0 0 0 2.6 1.5l.4 2.4h4.6l.4-2.4a8.6 8.6 0 0 0 2.6-1.5l2.2 1 2-3.4-2.1-1.2Z" /></>,
  activity: <><path d="M4 12h3l2-6 4 12 2-6h5" /></>,
  tool: <><path d="M14.5 6.5a4 4 0 0 0-5 5L4 17l3 3 5.5-5.5a4 4 0 0 0 5-5l-2.2 2.2-3-3 2.2-2.2Z" /></>,
  search: <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4 4" /></>,
  sort: <><path d="M4 6.5h16M7 12h10M10 17.5h4" /></>,
  outline: <path d="M3 5h2m4 0h12M7 12h2m4 0h8M3 19h2m4 0h12" />,
  extension: <><path d="M8 4h4v4h4v4h4v4h-4v4h-4v-4H8v-4H4V8h4V4Z" /><path d="M8 8h8v8H8Z" /></>,
  artifact: <><path d="M6 3h9l3 3v15H6V3Z" /><path d="M15 3v4h4" /><path d="M9 12h6M9 16h6" /></>,
  session: <><path d="M5 5h14v11H9l-4 3V5Z" /></>,
  question: <><path d="M20.8 11.5c0 5-3.7 8.5-8.8 8.5-1.4 0-2.5-.2-3.7-.7L3.5 21l1.3-4.9a9 9 0 1 1 16-4.6Z"/><path d="M9.6 9a2.4 2.4 0 1 1 3.8 2c-.8.5-1.4 1.1-1.4 2m0 2.6h.01"/></>,
  copy: <><rect x="8" y="8" width="11" height="11" rx="2" /><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" /></>,
  branch: <><path d="M4 19h3c5 0 5-8 10-8h3M15 6l5 5-5 5M4 5h3c2.5 0 3.8 2.1 5 4" /></>,
  thumbUp: <><path d="M7 10v10H4V10h3Z" /><path d="M7 19h9.2a2 2 0 0 0 1.9-1.4l1.7-5.4A2 2 0 0 0 17.9 9H14l.6-2.8A2.5 2.5 0 0 0 12.2 3L7 10v9Z" /></>,
  thumbDown: <><path d="M7 14V4H4v10h3Z" /><path d="M7 5h9.2a2 2 0 0 1 1.9 1.4l1.7 5.4a2 2 0 0 1-1.9 2.6H14l.6 2.8a2.5 2.5 0 0 1-2.4 3.2L7 14V5Z" /></>,
  stop: <><rect x="7" y="7" width="10" height="10" rx="1.5" fill="currentColor" stroke="none" /></>,
  arrowUp: <><path d="m7 11 5-5 5 5" /><path d="M12 6v12" /></>,
  appearance: <><circle cx="12" cy="12" r="4" /><path d="M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5" /></>,
  agent: <><path d="M10 3c1 5 2 6 7 7-5 1-6 2-7 7-1-5-2-6-7-7 5-1 6-2 7-7Z" /><path d="M19 14v7m-3.5-3.5h7" /></>,
  subagents: <><circle cx="12" cy="5" r="2.5" /><circle cx="5" cy="18" r="2.5" /><circle cx="19" cy="18" r="2.5" /><path d="M12 7.5V12M5 15.5V12h14v3.5" /></>,
  shield: <><path d="M12 3 4 6v6c0 4 4 7 8 9 4-2 8-5 8-9V6Z" /><path d="m8 12 3 3 5-6" /></>,
  hand: <><path d="M8 12V5a1.5 1.5 0 0 1 3 0v6-7a1.5 1.5 0 0 1 3 0v7-5a1.5 1.5 0 0 1 3 0v6-3a1.5 1.5 0 0 1 3 0v7a7 7 0 0 1-7 7h-1a6 6 0 0 1-5-3L3.5 13a1.7 1.7 0 0 1 2.7-2L8 13" /></>,
  server: <><rect x="3" y="3" width="18" height="7" rx="2" /><rect x="3" y="14" width="18" height="7" rx="2" /><path d="M7 6.5h.01M7 17.5h.01M11 6.5h6M11 17.5h6" /></>,
  git: <><circle cx="6" cy="5" r="2" /><circle cx="6" cy="19" r="2" /><circle cx="18" cy="19" r="2" /><path d="M6 7v10M8 5c7 0 10 5 10 12" /></>,
  account: <><circle cx="12" cy="8" r="3.5" /><path d="M5 21v-1a7 7 0 0 1 14 0v1" /></>,
  check: <><path d="m5 12 4 4L19 6" /></>,
  pause: <><circle cx="12" cy="12" r="9" /><path d="M9 8v8m6-8v8" /></>,
  warning: <><circle cx="12" cy="12" r="9" /><path d="M12 7v6M12 17h.01" /></>,
  dot: <><circle cx="12" cy="12" r="3.5" fill="currentColor" stroke="none" /></>,
  spinner: <><circle cx="12" cy="12" r="8" opacity=".24"/><path d="M12 4a8 8 0 0 1 8 8"/></>,
  fileDiff: <><rect x="4" y="3" width="16" height="18" rx="2.5" /><path d="M9 9h6m-3-3v6m-3 4h6" /></>,
  file: <><path d="M14 3H6v18h12V7l-4-4ZM14 3v5h4" /></>,
  folderOpen: <><path d="M2.4 17.7V6.5a2 2 0 0 1 2-2H9l2.5 2.4h6.7q2 0 2 2v1M2.4 17.2l2.2-5.7a2.5 2.5 0 0 1 2.3-1.6h13.5a1.6 1.6 0 0 1 1.4 2.2l-2.1 5.6q-.6 1.7-2.5 1.7H4.1q-2.1 0-1.7-2.2Z"/></>,
  newFile: <><path d="M10 21H5V3h9l4 4v4M14 3v5h4M17 14v8m-4-4h8" /></>,
  newFolder: <><path d="M10 20H3V5h6l2 2h10v5M17 14v8m-4-4h8" /></>,
  minus: <><path d="M5 12h14" /></>,
  showWindow: <><path d="M13 4h7v7M20 4l-9 9M9 6H5a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-4"/></>,
  maximize: <><rect x="5" y="5" width="14" height="14" rx="1" /></>,
  chevronLeft: <><path d="m15 6-6 6 6 6" /></>,
} as const;

export type UiIconName = keyof typeof UI_ICON_GLYPHS;
export const UI_ICON_NAMES = Object.freeze(Object.keys(UI_ICON_GLYPHS) as UiIconName[]);
export const UI_ICON_ROLES = {
  settings: {
    workspace: 'folder', general: 'settings', appearance: 'appearance',
    agent: 'agent', environment: 'terminal', permissions: 'shield',
    models: 'server', plugins: 'extension', about: 'info',
  },
  activity: { explorer: 'folder', git: 'git', search: 'search', settings: 'settings', account: 'account' },
} as const satisfies Record<string, Record<string, UiIconName>>;

export interface UiIconProps {
  name: UiIconName;
  className?: string;
  size?: number;
  title?: string;
}

export default function UiIcon({ name, className, size = 18, title }: UiIconProps) {
  return <svg className={className} data-ui-icon={name} viewBox="0 0 24 24"
    width={size} height={size} fill="none" stroke="currentColor" strokeWidth="1.65"
    strokeLinecap="round" strokeLinejoin="round" focusable="false"
    aria-hidden={title ? undefined : true} role={title ? 'img' : undefined} aria-label={title}>
    {title && <title>{title}</title>}
    {UI_ICON_GLYPHS[name]}
  </svg>;
}
