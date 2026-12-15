import { forwardRef, type ComponentPropsWithoutRef } from 'react';
import UiIcon from '../icons/registry';
import './controls.css';

type Props = ComponentPropsWithoutRef<'input'> & {
  'aria-label': string;
  variant?: 'subtle' | 'outline';
};

export const SearchField = forwardRef<HTMLInputElement, Props>(function SearchField(
  { className, variant = 'subtle', ...props }, ref,
) {
  return <label className={`ac-search-field${className ? ' ' + className : ''}`} data-variant={variant}>
    <UiIcon name="search" />
    <input ref={ref} {...props} />
  </label>;
});
