import type { HTMLAttributes, ReactNode } from 'react';
import { Button, type ButtonProps, UiIcon, type UiIconName } from '../../ui-components';
import './teamDecision.css';

type Props = HTMLAttributes<HTMLElement> & {
  icon: UiIconName;
  title: string;
  source?: ReactNode;
  actions?: ReactNode;
};

/** Project rail and member reader share the composer's decision surface. */
export function TeamDecision({icon, title, source, actions, children, className = '', ...attributes}: Props) {
  return <article {...attributes} aria-label={title}
    className={`local-agent__interaction-panel local-agent__decision-card team-decision-card ${className}`}>
    <section className="local-agent__decision team-decision" data-approval-view="summary">
      <header className="local-agent__decision-heading">
        <span className="local-agent__decision-mark" aria-hidden="true"><UiIcon name={icon} size={17}/></span>
      </header>
      <strong className="local-agent__decision-title">{title}</strong>
      {source && <span className="team-decision-source">{source}</span>}
      {children}
      {actions && <div className="local-agent__decision-actions">
        <div className="local-agent__approval-primary">{actions}</div>
      </div>}
    </section>
  </article>;
}

export function TeamDecisionRow({icon, children, source, ...button}: ButtonProps & {icon: UiIconName; source: string}) {
  return <Button {...button} size="compact" className="local-agent__question-choice project-blocker">
    <span className="local-agent__question-option-marker"><UiIcon name={icon} size={15}/></span>
    <span className="local-agent__question-option-copy">
      <strong>{children}</strong>
      {source && <span className="local-agent__question-description">{source}</span>}
    </span>
    <UiIcon name="chevronRight" size={14}/>
  </Button>;
}
