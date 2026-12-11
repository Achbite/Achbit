import { useLayoutEffect, type RefObject } from 'react';
import type { ProjectAttemptTarget } from '../local-agent/readerState';

/** Only the addressed attempt can reveal a diagnostic or an action for the selected record. */
export function useAttemptAnchor(root: RefObject<HTMLElement | null>, targetRequest: ProjectAttemptTarget | undefined, active: boolean) {
  useLayoutEffect(() => {
    const element=root.current;
    const anchor=targetRequest?.anchor;
    if (!element || !active || !anchor) return;
    let located: HTMLElement | undefined;
    const reveal=() => {
      const target=Array.from(element.querySelectorAll<HTMLElement>('[data-attempt-anchor]'))
        .find(row=>row.dataset.attemptAnchor===anchor);
      if (!target || target===located) return;
      for (let parent=target.parentElement; parent && parent!==element; parent=parent.parentElement) {
        if (parent instanceof HTMLDetailsElement) parent.open=true;
      }
      located?.removeAttribute('data-located');
      located=target;
      target.setAttribute('data-located','true');
      target.focus({preventScroll:true});
      target.scrollIntoView({block:'center',inline:'nearest'});
    };
    reveal();
    const observer=new MutationObserver(reveal);
    observer.observe(element,{childList:true,subtree:true});
    return ()=>{observer.disconnect();located?.removeAttribute('data-located');};
  },[root,targetRequest,active]);
}
