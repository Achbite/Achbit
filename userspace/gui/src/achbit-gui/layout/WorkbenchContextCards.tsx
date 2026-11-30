import { useId, useLayoutEffect, useRef, type ComponentPropsWithoutRef, type ReactNode } from 'react';
import type { TodoStatus } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { Button, IconButton, PanelHeader, UiIcon } from '../../ui-components';
import { focusOpenedPanel, useInteractionFocus } from '../../components/shared/interactionFocus';
import '../styles/contextCards.css';

type CardProps = Pick<ComponentPropsWithoutRef<'section'>, 'className'>;
export interface ProgressRow { text: ReactNode; status: TodoStatus; label: string }

/** These are reported facts, not selectable tasks. Keep meaningful numbers inside their text. */
export function TaskProgressCard({ language, rows, note, className = '', ...rest }: CardProps & {
  language: UiLanguage; rows: readonly ProgressRow[]; note?: string;
}) {
  const heading = useId();
  return <section {...rest} className={`achbit-gui-task-list-card ${className}`.trim()} aria-labelledby={heading}>
    <PanelHeader className="achbit-gui-task-list-card__title"><h2 id={heading}>{t(language, 'achbitGui.tasks.title')}</h2></PanelHeader>
    {rows.length ? <ul className="achbit-gui-task-list" role="list" aria-labelledby={heading}>
      {rows.map((row, index) => <li key={index} className="achbit-gui-task-item" data-status={row.status}>
        <span className="achbit-gui-task-item__dot" aria-hidden="true" />
        <span className="achbit-gui-task-item__body">
          <span className="achbit-gui-task-item__title">{row.text}</span>
          <span className="achbit-gui-task-item__status">{row.label}</span>
        </span>
      </li>)}
    </ul> : <p className="achbit-gui-task-list-card__empty">{t(language, 'achbitGui.tasks.empty')}</p>}
    {note && <p className="achbit-gui-task-list-card__note">{note}</p>}
  </section>;
}

/** Expand only the list in this card. The owner still supplies the ordered deliveries and their actions. */
export function OutputListCard({ language, expanded, canExpand, onExpandedChange, children, className = '', ...rest }: CardProps & {
  language: UiLanguage; expanded: boolean; canExpand: boolean; onExpandedChange(next: boolean): void; children: ReactNode;
}) {
  const heading = useId(), list = useId();
  const panel = useRef<HTMLElement>(null), trigger = useRef<HTMLButtonElement>(null), requested = useRef(false);
  const interaction = useInteractionFocus();
  const toggle = (next: boolean) => { requested.current = true; onExpandedChange(next); };
  useLayoutEffect(() => {
    if (requested.current && panel.current) focusOpenedPanel(panel.current, trigger.current, interaction);
    requested.current = false;
  }, [expanded, interaction]);
  return <section {...rest} ref={panel} aria-labelledby={heading} tabIndex={-1}
    className={`achbit-gui-task-list-card achbit-gui-output-card${expanded ? ' achbit-gui-output-page' : ''} ${className}`.trim()}
    onKeyDown={event => {
      if (expanded && event.key === 'Escape' && !event.defaultPrevented) {
        event.preventDefault(); event.stopPropagation(); toggle(false);
      }
    }}>
    <PanelHeader className="achbit-gui-task-list-card__title">
      {expanded && <IconButton ref={trigger} size="compact" icon="chevronLeft" className="achbit-gui-output-back"
        aria-label={t(language, 'achbitGui.outputs.back')} aria-controls={list} aria-expanded={true} onClick={() => toggle(false)} />}
      <h2 id={heading}>{t(language, 'achbitGui.outputs.title')}</h2>
    </PanelHeader>
    <div id={list} className="achbit-gui-output-list">{children}</div>
    {canExpand && !expanded && <Button ref={trigger} size="compact" className="achbit-gui-output-more"
      aria-controls={list} aria-expanded={false} onClick={() => toggle(true)}>
      <UiIcon name="chevronRight" size={14} />{t(language, 'achbitGui.outputs.showAll')}
    </Button>}
  </section>;
}
