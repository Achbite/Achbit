import { useFilePathHint } from './useFilePathHint';
import { useEffect, useState } from 'react';
import type { ConversationResourceReadResult } from '../../services/localAgentApi';
import { t, type UiLanguage } from '../../i18n';
import { useConversationHost } from './ConversationHost';
import { requestReader } from './readerState';
import { resourceFilename } from './resourceLinks';

/** Same workspace resource as the Reader; label it as current content, not a historical tool snapshot. */
export function FileReadPreview({ sessionId, workspaceId, path, hintPath, language }: {
  sessionId: string; workspaceId: string; path: string; hintPath?: string; language: UiLanguage;
}) {
  const link = useFilePathHint(sessionId)(workspaceId, hintPath ?? path);
  const { resources } = useConversationHost();
  const [state, setState] = useState<{ result?: ConversationResourceReadResult; error?: string }>({});
  useEffect(() => {
    const controller = new AbortController();
    setState({});
    void resources.readResourceReference(sessionId, { workspaceId, logicalPath: path }, controller.signal)
      .then(result => { if (!controller.signal.aborted) setState({ result }); })
      .catch(error => { if (!controller.signal.aborted) setState({ error: String(error) }); });
    return () => controller.abort();
  }, [resources, sessionId, workspaceId, path]);
  return <section className="conversation-changes conversation-changes--inline">
    <div className="conversation-change-row">
      <button type="button" className="conversation-change-file" {...link.button}
        onClick={() => requestReader(sessionId, { kind: 'workspace', workspaceId, logicalPath: path })}>
        <span {...link.name}>{resourceFilename(path)}</span><small>{t(language, 'preview.current')}</small>
      </button>
      {link.hint}
      {state.error ? <p className="conversation-inline-notice" role="alert">{state.error}</p>
        : !state.result ? <p className="conversation-inline-notice" role="status">{t(language, 'preview.reading')}</p>
        : <>
          <div className="conversation-inline-code">
            {state.result.content.split('\n').map((line, index) => <div className="conversation-inline-line" key={index}>
              <span className="conversation-inline-number">{state.result!.startLine + index}</span><code>{line || '\u200b'}</code>
            </div>)}
          </div>
          {state.result.truncated && <p className="conversation-inline-notice">{t(language, 'preview.truncated')}</p>}
        </>}
    </div>
  </section>;
}
