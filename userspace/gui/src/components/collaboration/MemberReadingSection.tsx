import { useLayoutEffect, useState, type ReactNode } from 'react';
import { DisclosureSummary } from '../../ui-components';

export function memberReadingPreview(text: string, limit = 86) {
  const line = text.trim().split(/\r?\n/, 1)[0] ?? '';
  const chars = Array.from(line);
  if (chars.length > limit) return chars.slice(0, limit).join('').trimEnd() + '…';
  return line;
}

export function MemberReadingSection({stage, title, children, reveal}: {
  stage: 'input' | 'execution' | 'delivery' | 'conversation';
  title: string;
  reveal?: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(!!reveal);
  useLayoutEffect(()=>{if(reveal)setOpen(true);},[reveal]);
  return <details className="member-reading-section" data-member-stage={stage} open={open} onToggle={event=>{
    if(event.target===event.currentTarget) setOpen(event.currentTarget.open);
  }}>
    <DisclosureSummary>{title}</DisclosureSummary>
    {open && <div className="member-reading-section__body">{children}</div>}
  </details>;
}
