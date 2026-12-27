import { createElement, useEffect, useLayoutEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type MouseEvent, type RefObject } from 'react';
import { useSettingsHelp } from '../settings-center/SettingsHelp';
import { useConversationHost } from './ConversationHost';
import { FileChangeHint } from './FileChangeHint';
import type { ChangedFile } from './fileChangeSummary';
import './filePathHint.css';

type Target = { sessionId: string; workspaceId: string; path: string };

/** A file gets one surface: recorded changes when available, otherwise its location. */
export function useFilePathHint(sessionId: string | null, files?: readonly ChangedFile[], list?: RefObject<HTMLElement | null>) {
  const { resources } = useConversationHost();
  const [target, setTarget] = useState<Target>();
  const [result, setResult] = useState<string>();
  const pending = useRef<number | undefined>(undefined);
  const cancelSwitch = () => { window.clearTimeout(pending.current); pending.current = undefined; };
  const file = target && files?.find(f => f.path === target.path && f.changes.at(-1)!.change.workspaceId === target.workspaceId);
  const valid = target && sessionId === target.sessionId && (!files || !!file);
  const description = valid && result && file
    ? createElement(FileChangeHint, { sessionId: target.sessionId, file, resolvedPath: result }) : valid ? result : null;
  const { open, ref, dismiss, helpId, helpEvents, help } = useSettingsHelp(description, {
    compact: true, above: true, avoid: list, deferred: true, label: result,
    className: `conversation-file-path-hint${file ? ' conversation-change-hint' : ''}`,
  });
  useLayoutEffect(() => {
    if (!open || !valid) {
      cancelSwitch();
      if (open) dismiss();
      if (target) { setTarget(undefined); setResult(undefined); }
    }
  }, [open, valid, target]);
  useEffect(() => cancelSwitch, []);
  useEffect(() => {
    if (!open || !valid || !target) return;
    const controller = new AbortController();
    const { signal } = controller;
    const { workspaceId, path } = target;
    const timer = window.setTimeout(async () => {
      let value = path;
      // Historical changes don't depend on the current workspace being reachable.
      if (file) setResult(path);
      if (!workspaceId.startsWith('input-workspace-') && !/^(?:[A-Za-z]:[\\/]|[\\/])/u.test(path)) {
        try {
          const location = await resources.resolveResourceReference(target.sessionId, { workspaceId, logicalPath: path }, signal);
          // A pasted file or an unmarked branch snapshot must never expose its private storage path.
          if (location.kind === 'file' && location.privateSnapshot === false) value = location.path;
        } catch { /* A deleted or disconnected file still has its recorded path. */ }
      }
      if (!signal.aborted) setResult(value);
    }, 240);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [valid, resources, target, open]);

  return (workspaceId: string, path: string) => {
    const active = open && valid && target.workspaceId === workspaceId && target.path === path;
    const select = () => {
      cancelSwitch();
      if (!sessionId || active) return;
      setResult(undefined);
      setTarget({ sessionId, workspaceId, path });
    };
    const hover = (event: MouseEvent<HTMLElement>) => {
      if (active || pending.current !== undefined) return;
      const { currentTarget: element, clientX, clientY } = event;
      // Crossing the rows on the way to an open preview must not replace it.
      if (list && ref.current) {
        pending.current = window.setTimeout(() => {
          pending.current = undefined;
          if (!element.matches(':hover') || !element.isConnected) return;
          select();
          helpEvents.onMouseEnter({ currentTarget: element, clientX, clientY });
        }, 135);
      } else { select(); helpEvents.onMouseEnter(event); }
    };
    const page = (event: KeyboardEvent<HTMLButtonElement>) => {
      if (!active || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey) return;
      const code = ref.current?.querySelector<HTMLElement>('.change-hint-code');
      if (!code || !['PageDown', 'PageUp', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return;
      event.preventDefault(); event.stopPropagation();
      if (event.key.startsWith('Page')) code.scrollTop += (event.key === 'PageDown' ? 1 : -1) * Math.max(22, code.clientHeight - 22);
      else code.scrollLeft += event.key === 'ArrowRight' ? 48 : -48;
    };
    return {
      button: {
        'aria-description': active && result ? result : path,
        'data-deferred-help': helpEvents['data-deferred-help'],
        'aria-describedby': active && result ? helpId : undefined,
        'data-escape-layer': active ? helpEvents['data-escape-layer'] : undefined,
        onFocus: (event: FocusEvent<HTMLButtonElement>) => { select(); helpEvents.onFocus(event); },
        onBlur: helpEvents.onBlur,
        onPointerDown: 'onPointerDown' in helpEvents ? helpEvents.onPointerDown : undefined,
        // Scrolling moves rows under a stationary pointer and fires mouseenter.
        // Only a real move over a file should start another preview.
        onMouseMove: files ? hover : undefined,
        onMouseLeave: (event: MouseEvent<HTMLButtonElement>) => { cancelSwitch(); helpEvents.onMouseLeave(event); },
        onKeyDown: files ? page : undefined,
      },
      name: files ? {} : { onMouseEnter: hover },
      hint: active ? help : null,
    };
  };
}
