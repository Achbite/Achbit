import { useId, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { Button, ContextMenu, IconButton } from '../../ui-components';
import './markdownReader.css';

const headingLabel = (heading: HTMLElement) => heading.dataset.outlineLabel ?? heading.textContent?.trim();

/** Publish only headings from the built-in preview, after the full tree has
 * replaced the opening page. A plugin or a source view owns its own document. */
export function useMarkdownOutline(container: RefObject<HTMLElement | null>, content: string, language: UiLanguage,
  onOutline: (headings: HTMLElement[]) => void) {
  useLayoutEffect(() => {
    const article = container.current?.querySelector('.conversation-markdown');
    if (!article) return;
    const ready = () => {
      if (article.getAttribute('aria-busy') === 'true') return;
      observer?.disconnect();
      if (article.querySelector('.conversation-markdown__pending-source')) return;
      const headings = article.querySelectorAll<HTMLElement>(':scope > :is(h1,h2,h3,h4,h5,h6), :scope > [data-footnotes] > h2');
      onOutline([...headings].filter(headingLabel));
    };
    const observer = article.getAttribute('aria-busy') === 'true' ? new MutationObserver(ready) : null;
    observer?.observe(article, { attributeFilter: ['aria-busy'] });
    ready();
    return () => { observer?.disconnect(); onOutline([]); };
  }, [container, content, language, onOutline]);
}

export function MarkdownOutline({ headings, language, reveal }: {
  headings: HTMLElement[]; language: UiLanguage; reveal(target: HTMLElement): void;
}) {
  const trigger = useRef<HTMLButtonElement>(null);
  const [anchor, setAnchor] = useState<DOMRect>();
  const menu = useId();
  const label = t(language, 'preview.documentOutline');
  const close = () => setAnchor(undefined);
  return <>
    <IconButton icon="outline" ref={trigger} className="reader-outline" aria-label={label}
      aria-haspopup="menu" aria-expanded={!!anchor} aria-controls={anchor ? menu : undefined}
      onClick={event => setAnchor(anchor ? undefined : event.currentTarget.getBoundingClientRect())} />
    {anchor && <ContextMenu x={anchor.right} y={anchor.bottom + 6} avoid={anchor} align="end" anchor={trigger}
      className="achbit-gui-session-context-menu reader-outline-menu" label={label} id={menu}
      onClose={reason => { close(); if (reason === 'escape') trigger.current?.focus({preventScroll: true}); }}>
      <div className="achbit-gui-session-context-menu__title">{label}</div>
      {headings.map((heading, index) => {
        const level = Number(heading.tagName[1]);
        return <Button key={index} role="menuitem" onClick={() => { close(); reveal(heading); }}>
          <span style={{ paddingInlineStart: (level - 1) * 12 }}>{headingLabel(heading)}</span>
        </Button>;
      })}
    </ContextMenu>}
  </>;
}
