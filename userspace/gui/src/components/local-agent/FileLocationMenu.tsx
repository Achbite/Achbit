import type { RefObject } from 'react';
import { Button, ContextMenu, UiIcon } from '../../ui-components';
import { useUiLanguage } from '../../useUiLanguage';

/** A user choice only. The caller resolves the original again in its own session. */
export function FileLocationMenu({ x, y, anchor, copy, locate, close }: {
  x: number; y: number; anchor?: RefObject<HTMLElement | null>; copy(): void; locate?: () => void; close(): void;
}) {
  const chinese = useUiLanguage() === 'zh-CN';
  const select = (action: () => void) => { close(); action(); };
  return <ContextMenu x={x} y={y} className="local-agent__path-menu" anchor={anchor}
    label={chinese ? '文件操作' : 'File actions'} onClose={close}>
    {locate && <Button role="menuitem" onClick={() => select(locate)}><UiIcon name="folderOpen" />
      {chinese ? '显示所在位置' : 'Show in folder'}</Button>}
    <Button role="menuitem" onClick={() => select(copy)}><UiIcon name="copy" />
      {chinese ? '复制路径' : 'Copy path'}</Button>
  </ContextMenu>;
}
