import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import React, { useEffect, useState } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button } from '../../ui-components';
import { collaboration } from '../../services/collaboration';
import { projectText } from './projectView';

export function PairingControl({ projectId, scopeSessionId, memberId, taskId, attemptId, language }: {
  projectId: string; scopeSessionId:string; memberId: string; taskId: string; attemptId: string; language: UiLanguage;
}) {
  const tr = projectText(language);
  const [issued, setIssued] = useState<Awaited<ReturnType<typeof collaboration.issuePairing>> | null>(null);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!issued) return;
    const timer = setTimeout(() => setIssued(null), Math.max(0, issued.expiresAt * 1000 - Date.now()));
    return () => clearTimeout(timer);
  }, [issued]);
  async function act() {
    if (busy) return;
    setError(''); setBusy(true);
    try {
      if (issued) {
        await collaboration.revokePairing(projectId, issued.pairingId, scopeSessionId);
        setIssued(null);
      } else {
        const receipt = await collaboration.issuePairing({ projectId, scopeSessionId, memberId, taskId, attemptId }, memberId);
        setIssued(receipt);
      }
    } catch (cause) { setError(String(cause)); } finally { setBusy(false); }
  }
  // Keep the short-lived code in this mounted attempt only.
  const handoff = issued && JSON.stringify({ address: issued.address, code: issued.code, projectId:issued.routingProjectId ?? issued.projectId ?? projectId, memberId, taskId, attemptId });
  return <section className="project-panel"><h3>{tr('pairing')}</h3>
    {issued && <><p>{tr('pairUntil', { time: new Date(issued.expiresAt * 1000).toLocaleTimeString(language) })}</p>
      <label>{tr('pairInput')}<textarea readOnly value={handoff ?? ''} onFocus={e => e.target.select()} /></label>
      <p><code>achbit-cli member pair BINDING_FILE</code></p></>}
    <Button disabled={busy} size="compact" onClick={() => void act()}>{tr(issued ? 'revoke' : 'issuePairing')}</Button>
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </section>;
}
