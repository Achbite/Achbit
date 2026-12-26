import { useEffect, useState, type FocusEvent, type MouseEvent } from 'react';
import { useSettingsHelp } from '../settings-center/SettingsHelp';
import { useConversationHost } from './ConversationHost';
import './filePathHint.css';

type Target = { sessionId: string; workspaceId: string; path: string };

/** Resolve only the hovered link, in the Session that owns the row. No content or binary probe. */
export function useFilePathHint(sessionId: string | null) {
  const { resources } = useConversationHost();
  const [target, setTarget] = useState<Target>();
  const [result, setResult] = useState<string>();
  const { open, helpId, helpEvents, help } = useSettingsHelp(result,
    { compact: true, above: true, deferred: true, className: 'conversation-file-path-hint' });
  useEffect(() => {
    if (!open || !target || target.sessionId !== sessionId) return;
    const controller = new AbortController();
    const { signal } = controller;
    const { workspaceId, path } = target;
    const timer = window.setTimeout(async () => {
      let value = path;
      // Pasted input is a private snapshot. Its storage path is not a user file location.
      if (!workspaceId.startsWith('input-workspace-') && !/^(?:[A-Za-z]:[\\/]|[\\/])/u.test(path)) {
        try {
          const location = await resources.resolveResourceReference(target.sessionId, { workspaceId, logicalPath: path }, signal);
          // Older Hosts return a storage path even for unmarked branch snapshots.
          if (location.kind === 'file' && location.privateSnapshot === false) value = location.path;
        } catch { /* A deleted or disconnected file still has its recorded path. */ }
      }
      if (!signal.aborted) setResult(value);
    }, 240);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [sessionId, resources, target, open]);

  return (workspaceId: string, path: string) => {
    const active = open && target?.sessionId === sessionId && target?.workspaceId === workspaceId && target.path === path;
    const select = () => {
      if (!sessionId || active) return;
      setResult(undefined);
      setTarget({ sessionId, workspaceId, path });
    };
    return {
      button: {
        title: active ? undefined : path,
        'aria-describedby': active && result ? helpId : undefined,
        'data-escape-layer': active ? helpEvents['data-escape-layer'] : undefined,
        onFocus: (event: FocusEvent<HTMLButtonElement>) => { select(); helpEvents.onFocus(event); },
        onBlur: helpEvents.onBlur,
        onPointerDown: 'onPointerDown' in helpEvents ? helpEvents.onPointerDown : undefined,
        onMouseLeave: helpEvents.onMouseLeave,
      },
      name: { onMouseEnter: (event: MouseEvent<HTMLSpanElement>) => { select(); helpEvents.onMouseEnter(event); } },
      hint: active ? help : null,
    };
  };
}
