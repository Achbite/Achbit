import type { ReactNode } from 'react';

/** Shared Reader geometry. Callers retain source attribution and their own Markdown, controls and links. */
export function ReaderMessage({author,name,itemId,source,meta,children}:{
  author:'assistant'|'human'|'input'; name?:string; itemId?:string; source?:string; meta?:ReactNode; children:ReactNode;
}) {
  return <article data-member-message={author} data-source-item={itemId} data-input-origin={source}
    className={'member-flow-message'+(author==='human'?' local-agent__message--user':'')} data-conversation-anchor={itemId}>
    {(name || meta) && <header className="member-flow-meta">{name && <span>{name}</span>}{meta}</header>}
    <div className="local-agent__message-content"><div className="local-agent__message-text">{children}</div></div>
  </article>;
}
