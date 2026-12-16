import { useEffect, useMemo, useRef, useState } from 'react';
import type { ActivityProjection, ToolOutputProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { isPendingShell } from './shellProgress';

/** Count only lines retained in the current stream snapshot, including a final partial line. */
export function ToolElapsed({ startedAt, output, language }: {
  startedAt?: string; output?: ToolOutputProjection; language: UiLanguage;
}) {
  const start = startedAt ? Number(startedAt) || Date.parse(startedAt) : NaN;
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!Number.isFinite(start)) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [start]);
  const count = useMemo(() => [output?.stdout, output?.stderr].reduce((sum, value) =>
    sum + (value ? (value.match(/\n/g)?.length ?? 0) + Number(!value.endsWith('\n')) : 0), 0),
  [output?.stdout, output?.stderr]);
  if (!Number.isFinite(start) && !count) return null;
  return <span className="local-agent__tool-elapsed">
    {Number.isFinite(start) && t(language, 'agent.tool.elapsed', { seconds: Math.max(0, Math.floor((now - start) / 1000)) })}
    {count > 0 && <>{Number.isFinite(start) && ' · '}{t(language, 'agent.tool.shell.lines', { count: output?.truncated ? `${count}+` : count })}</>}
  </span>;
}

/** The two presentations submit the same single-call decision. Only a terminal fact confirms a stop. */
export function useShellStop(sessionId: string | null, activity: ActivityProjection) {
  const { runId, callId, status } = activity;
  const canStop = Boolean(sessionId && runId && callId && status === 'active' && isPendingShell(activity));
  const [stopping, setStopping] = useState(false);
  const [error, setError] = useState<string>();
  const request = useRef<symbol | null>(null);
  useEffect(() => {
    setStopping(false); setError(undefined);
    return () => { request.current = null; };
  }, [sessionId, runId, callId, status]);
  const stop = async () => {
    if (!canStop || !sessionId || !callId || request.current) return;
    const token = Symbol(); request.current = token;
    setStopping(true); setError(undefined);
    try { await useLocalAgentStore.getState().cancelTool(sessionId, runId, callId); }
    catch (reason) {
      if (request.current === token) { request.current = null; setError(String(reason)); setStopping(false); }
    }
  };
  return { canStop, stopping, stop, error };
}

export function ShellLiveOutput({ output, language }: { output?: ToolOutputProjection; language: UiLanguage }) {
  return <div className="local-agent__shell-result">
    {output?.truncated && <small>{t(language, 'agent.tool.shell.truncated')}</small>}
    {(['stdout', 'stderr'] as const).map(stream => output?.[stream] && <section key={stream}>
      <span>{t(language, `agent.tool.shell.${stream}`)}</span><pre>{output[stream]}</pre>
    </section>)}
    {!output?.stdout && !output?.stderr && <small>{t(language, 'agent.tool.shell.noOutputYet')}</small>}
  </div>;
}
