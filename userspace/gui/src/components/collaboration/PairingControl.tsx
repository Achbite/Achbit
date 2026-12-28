import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useEffect, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { useConversationHost } from '../local-agent/ConversationHost';
import { projectText } from './projectView';
import { TeamDecision } from './TeamDecision';

export function PairingControl({ projectId, scopeSessionId, memberId, taskId, attemptId, language, subject }: {
  projectId: string; scopeSessionId:string; memberId: string; taskId: string; attemptId: string; language: UiLanguage;
  subject:string;
}) {
  const tr = projectText(language);
  const host = useConversationHost();
  const [issued, setIssued] = useState<Awaited<ReturnType<typeof collaboration.issuePairing>> | null>(null);
  const [copied, setCopied] = useState(false);
  const [copyError, setCopyError] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!issued) return;
    const timer = setTimeout(() => setIssued(null), Math.max(0, issued.expiresAt * 1000 - Date.now()));
    return () => clearTimeout(timer);
  }, [issued]);
  async function act() {
    if (busy) return;
    setError(''); setBusy(true); setCopied(false); setCopyError('');
    try {
      if (issued) {
        await collaboration.revokePairing(projectId, issued.pairingId, scopeSessionId);
        setIssued(null);
      } else {
        const receipt = await collaboration.issuePairing({ projectId, scopeSessionId, memberId, taskId, attemptId });
        setIssued(receipt);
      }
    } catch (cause) { setError(String(cause)); } finally { setBusy(false); }
  }
  // The CLI needs the full routing envelope, even though the card shows only the code.
  const handoff = issued && JSON.stringify({ address: issued.address, code: issued.code, projectId:issued.routingProjectId ?? issued.projectId ?? projectId, memberId, taskId, attemptId });
  async function copyPairing() {
    if (!handoff || busy) return;
    setBusy(true); setCopyError(''); setCopied(false);
    try { await host.copyText(handoff); setCopied(true); }
    catch (cause) { setCopyError(String(cause)); }
    finally { setBusy(false); }
  }
  return <TeamDecision icon="link" title={tr('pairPrompt')} source={subject} actions={issued ? <>
    <Button disabled={busy} size="compact" onClick={() => void copyPairing()}>{tr(copied?'pairCopied':'pairCopy')}</Button>
    <Button disabled={busy} size="compact" onClick={() => void act()}>{tr('revoke')}</Button>
  </> : <Button disabled={busy} size="compact" variant="primary" className="local-agent__decision-allow" onClick={() => void act()}>
    {tr('issuePairing')}
  </Button>}>
    {issued ? <>
      <p>{tr('pairUntil', { time: new Date(issued.expiresAt * 1000).toLocaleTimeString(language) })}</p>
      <input className="local-agent__decision-command" readOnly aria-label={tr('pairCode')}
        value={issued.code} onFocus={e => e.target.select()}/>
      <p>{tr('pairUsage')} <code>achbit-cli member pair BINDING_FILE</code></p>
      {copyError && <>
        <CollaborationErrorNotice language={language} error={copyError}/>
        <label>{tr('pairInput')}<textarea readOnly value={handoff ?? ''} onFocus={e => e.target.select()} /></label>
      </>}
    </> : <p>{tr('pairScope')}</p>}
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </TeamDecision>;
}
