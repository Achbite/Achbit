import type { ComponentPropsWithRef, ReactNode } from 'react';
import './controls.css';

type GroupProps = Omit<ComponentPropsWithRef<'div'>, 'role'> & { role?: 'group' | 'radiogroup' };

export function SegmentedControl({ role = 'group', className = '', ...props }: GroupProps) {
  return <div {...props} role={role} className={`ac-segmented-control ${className}`.trim()} data-ui-component="SegmentedControl" />;
}

type RadioSegmentProps = Omit<ComponentPropsWithRef<'input'>, 'type' | 'children'> & { children: ReactNode };

export function RadioSegment({ children, title, ...input }: RadioSegmentProps) {
  return <label className="ac-radio-segment" title={title}>
    <input {...input} type="radio" data-ui-component="RadioSegment" />
    <span className="ac-radio-segment__label">{children}</span>
  </label>;
}
