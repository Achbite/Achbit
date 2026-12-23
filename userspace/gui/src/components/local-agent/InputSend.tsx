import { IconButton, type IconButtonProps } from '../../ui-components';

/** Form answers and message drafts share one submit affordance. */
export function InputSend({ type = 'submit', ...props }: Omit<IconButtonProps, 'icon' | 'className'>) {
  return <IconButton {...props} type={type} className="local-agent__send" icon="arrowUp" />;
}
