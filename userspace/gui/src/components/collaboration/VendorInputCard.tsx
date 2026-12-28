import type { CollaborationAgentKind, CollaborationVendorInput } from '@achbit/protocol';
import { useRef, useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { collaboration } from '../../services/collaboration';
import { InteractionOptions } from '../local-agent/InteractionOptions';
import { ConversationSessionScope } from '../local-agent/ConversationSessionScope';
import { InteractionCard } from '../local-agent/InteractionCard';
import { CollaborationErrorNotice } from './CollaborationErrorNotice';
import { TeamDecision } from './TeamDecision';

type Props = {
  projectId: string;
  question: CollaborationVendorInput;
  language: UiLanguage;
  kind?: CollaborationAgentKind;
  member?: string;
  draft?: string;
  onDraftChange?(value: string): void;
};

const codexFieldOrder = ['command: ', 'cwd: ', 'grantRoot: ', 'reason: ', 'itemId: '];

// A multiline field starts with a bare key. Remove only the two spaces added
// by vendor_input.rs, including on blank lines and lines that look like keys.
function codexFields(lines: string[]) {
  const fields: string[] = [];
  for (let i = 0; i < lines.length; i++) {
    const key = lines[i];
    if (!codexFieldOrder.includes(key + ' ') || !lines[i + 1]?.startsWith('  ')) {
      fields.push(key);
      continue;
    }
    const value: string[] = [];
    while (lines[i + 1]?.startsWith('  ')) value.push(lines[++i].slice(2));
    fields.push(key + ' ' + value.join('\n'));
  }
  return fields;
}

/** vendor_input.rs projects approval fields into a single prompt. Only interpret the
 * recorded executor's confirmation format. Ordinary member questions remain verbatim. */
function vendorPermission(kind: Props['kind'], question: CollaborationVendorInput, language: UiLanguage) {
  if (question.kind !== 'confirmation' || question.allowFreeform || !question.options?.length) return;
  const [operation, ...body] = question.prompt.split('\n');
  if (kind === 'dsh') {
    return {title: operation || t(language, 'agent.approval.question'), target: body.join('\n'), reason: ''};
  }
  if (kind !== 'codex' || (operation !== 'Run command' && operation !== 'Apply file changes')) return;
  const title = t(language, operation === 'Run command' ? 'collaboration.question.command' : 'collaboration.question.files');
  const lines = codexFields(body);
  const item = lines.at(-1)?.startsWith('itemId: ') ? lines.pop() : undefined;
  // Older records have no continuation marker. Keep unfamiliar lines together.
  let last = -1;
  for (const line of lines) {
    const index = codexFieldOrder.findIndex(field => line.startsWith(field));
    if (index <= last) return { title, target: lines.join('\n'), reason: '' };
    last = index;
  }
  const reason = lines.at(-1)?.startsWith('reason: ') ? lines.pop()?.slice('reason: '.length) ?? '' : '';
  const target = lines.map(line => {
    if (line.startsWith('command: ')) return line.slice('command: '.length);
    if (line.startsWith('cwd: ')) return `${t(language, 'agent.tool.shell.cwd')} · ${line.slice('cwd: '.length)}`;
    if (line.startsWith('grantRoot: ')) return `${t(language, 'collaboration.question.grantRoot')} · ${line.slice('grantRoot: '.length)}`;
    return line;
  }).join('\n');
  return {title, target: target || item || '', reason};
}

export function VendorInputCard({projectId, question, kind, language, member, draft, onDraftChange}: Props) {
  const permission = vendorPermission(kind, question, language);
  const respond = (response: string) => collaboration.answerVendorInput(projectId, question, response);
  const executor = kind === 'codex' ? 'Codex' : kind === 'dsh' ? 'DSH' : kind === 'pi' ? 'Pi' : '';
  const source = member && member !== executor ? [member, executor].filter(Boolean).join(' · ') : executor;
  const pending = question.status === 'pending';
  const prompt = permission ? [permission.title, permission.reason, permission.target].filter(Boolean).join('\n') : question.prompt;
  return <ConversationSessionScope.Provider value={question.vendorSessionId}>
    {permission && pending
      ? <VendorPermission {...{question, kind, language, source, respond, ...permission}}/>
      : <InteractionCard language={language} interaction={permission ? {...question, prompt} : question}
          literalPrompt={kind === 'codex' && Boolean(permission)}
          scrollablePrompt={pending} promptSource={pending ? executor : undefined}
          draft={draft} onDraftChange={onDraftChange && ((_, value) => onDraftChange(value))}
          onRespond={respond} renderError={error => <CollaborationErrorNotice language={language} error={error}/>}/>}
  </ConversationSessionScope.Provider>;
}

function VendorPermission({question, kind, language, source, title, target, reason, respond}:
  Pick<Props, 'question' | 'kind' | 'language'> & {
    source: string; title: string; target: string; reason: string; respond(value: string): Promise<unknown>;
  }) {
  const sending = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  async function answer(id: string) {
    if (sending.current) return;
    sending.current = true;
    setBusy(true);
    setError('');
    try { await respond(id); }
    catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { sending.current = false; setBusy(false); }
  }
  const options = question.options ?? [];
  // DSH supplies its own IDs, labels and scopes. Do not invent an accept action.
  const primary = (id: string) => kind === 'codex' ? id === 'accept' : id === 'once' || id === 'allow_once';
  const actions = <InteractionOptions surface="card" interactionId={question.interactionId} options={options}
    disabled={busy} primaryAction={primary} onAnswer={id => void answer(id)} />;
  return <TeamDecision icon="shield" title={title} source={source} actions={actions} aria-busy={busy}>
    {reason && <p>{reason}</p>}
    {target && <pre className="local-agent__decision-command"><code dir="ltr">{target}</code></pre>}
    {kind === 'codex' && options.length === 1 && options[0].id === 'decline' &&
      <p>{t(language, 'collaboration.question.declineOnly')}</p>}
    {error && <CollaborationErrorNotice language={language} error={error}/>}
  </TeamDecision>;
}
