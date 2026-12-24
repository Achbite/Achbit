import { t } from '../../i18n';
import type { RefObject } from 'react';
import { Button, ContextMenu, UiIcon } from '../../ui-components';
import { useUiLanguage } from '../../useUiLanguage';

/** A user choice only. The caller resolves the original again in its own session. */
export function FileLocationMenu({ x, y, anchor, copy, locate, close }: {
  x: number; y: number; anchor?: RefObject<HTMLElement | null>; copy(): void; locate?: () => void; close(): void;
}) {
  const language = useUiLanguage();
  const select = (action: () => void) => { close(); action(); };
  return <ContextMenu x={x} y={y} className="local-agent__path-menu" anchor={anchor}
    label={t(language, 'conversation.fileLocationMenu.fileActions')} onClose={reason => {
      close();
      if (reason === 'escape') anchor?.current?.focus({ preventScroll: true });
    }}>
    {locate && <Button role="menuitem" onClick={() => select(locate)}><UiIcon name="folderOpen" />
      {t(language, 'conversation.fileLocationMenu.showInFolder')}</Button>}
    <Button role="menuitem" onClick={() => select(copy)}><UiIcon name="copy" />
      {t(language, 'conversation.fileLocationMenu.copyPath')}</Button>
  </ContextMenu>;
}
