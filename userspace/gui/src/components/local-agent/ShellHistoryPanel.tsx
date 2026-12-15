import React, { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react';
import { IconButton, UiIcon } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';
import { useConversationHost } from './ConversationHost';
import './shellHistoryPanel.css';

function OutputWindow({ language, stdout, stderr, live }: {
  language: UiLanguage; stdout: string; stderr: string; live: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const follow = useRef(live);
  const update = () => {
    const node = ref.current;
    if (!node) return;
    const below = node.scrollHeight - node.clientHeight - node.scrollTop > 1;
    node.toggleAttribute('data-above', node.scrollTop > 1);
    node.toggleAttribute('data-below', below);
    follow.current = !below;
  };
  useLayoutEffect(() => {
    const node = ref.current!;
    if (live && follow.current) node.scrollTop = node.scrollHeight;
    update();
  }, [stdout, stderr, live]);
  useLayoutEffect(() => {
    const observer = new ResizeObserver(update);
    observer.observe(ref.current!);
    return () => observer.disconnect();
  }, []);
  return <div ref={ref} role="region" tabIndex={0} aria-label={t(language,'agent.tool.shell.output')}
    className="ac-shell-log" onScroll={update}>
    {stdout && <div role="group" aria-label={t(language, 'agent.tool.shell.stdout')}><pre>{stdout}</pre></div>}
    {stderr && <div role="group" aria-label={t(language, 'agent.tool.shell.stderr')}><pre>{stderr}</pre></div>}
  </div>;
}

interface PanelProps {
  command: string; status: string; language: UiLanguage;
  stdout?: string; stderr?: string; truncated?: boolean; live: boolean; success: boolean;
  error?: string; problem: boolean; children: ReactNode; pending?: ReactNode; elapsed?: ReactNode;
}
export function ShellHistoryPanel({ command, language, status, stdout = '', stderr = '', truncated,
  live, success, problem, error, children, elapsed, pending }: PanelProps) {
  const [details, setDetails] = useState(false);
  const [copy, setCopy] = useState<'idle'|'done'|'error'>('idle');
  const host = useConversationHost();
  useEffect(() => {
    if (copy === 'idle') return;
    const timer = window.setTimeout(() => setCopy('idle'), 1800);
    return () => window.clearTimeout(timer);
  }, [copy]);
  const hasOutput = Boolean(stdout || stderr);
  const copyText = async () => {
    try {
      const separator = stdout && stderr && !stdout.endsWith('\n') ? '\n' : '';
      await host.copyText(hasOutput ? stdout + separator + stderr : command);
      setCopy('done');
    } catch { setCopy('error'); }
  };
  const label = (key: string) => t(language,'agent.tool.shell.' + key);
  return <section className="local-agent__shell-result ac-shell-panel" aria-label="Shell">
    <header><span>Shell</span>
      <div className="ac-shell-actions">
        {!problem && <IconButton icon="info" aria-label={label('executionDetails')} aria-expanded={details}
          onClick={() => setDetails(!details)} size="compact" />}
        <IconButton icon={copy === 'done' ? 'check' : 'copy'} onClick={copyText} size="compact"
          aria-label={label(copy === 'done' ? 'copied' : hasOutput ? 'copyOutput' : 'copyCommand')} />
      </div>
    </header>
    <pre className="ac-shell-command" tabIndex={0} aria-label={label('command')}><span aria-hidden="true">$ </span>{command}</pre>
    {error && <div className="ac-shell-error" role="status">{error}</div>}
    {hasOutput && <OutputWindow stdout={stdout} stderr={stderr} language={language} live={live} />}
    {live && !hasOutput && !pending && <small role="status">{label('noOutputYet')}</small>}
    {pending}
    {copy === 'error' && <small role="alert">{label('copyFailed')}</small>}
    <footer>
      {problem && <button type="button" className="ac-shell-expand" aria-expanded={details} onClick={() => setDetails(!details)}>
        {label('executionDetails')}<UiIcon name="chevronRight" size={12}/></button>}
      {elapsed}{truncated && <span>{label('truncated')}</span>}
      <span className="ac-shell-outcome" data-problem={problem || undefined}>
        {success && <UiIcon name="check" size={13}/>}{status}
      </span>
    </footer>
    {(problem || details) && <div className="local-agent__shell-diagnostics" hidden={!details}>{children}</div>}
  </section>;
}
