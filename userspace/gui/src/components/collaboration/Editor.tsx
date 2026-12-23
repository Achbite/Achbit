import {CollaborationErrorNotice} from './CollaborationErrorNotice';
import { useId, useLayoutEffect, useRef, useState, type FormEvent, type ReactNode } from 'react';
import type { UiLanguage } from '../../i18n';
import { Button, CloseButton, ModalDialog, PanelHeader } from '../../ui-components';
import WindowControls from '../window-controls/WindowControls';
import { projectText } from './projectView';
import { useInterfaceReloadGuard } from '../../services/interfaceReload';
import './projectEditor.css';

export function Editor({ title, titleHelp, step, children, language, draft, submit, submitLabel, onClose, onSave }: { language: UiLanguage; onClose(): void; onSave(): void;
  title: string; titleHelp?: ReactNode; step?: string; children: ReactNode; draft: unknown; submitLabel?: string; submit(): Promise<unknown>;
}) {
  const tr = projectText(language);
  const titleId = useId();
  const form = useRef<HTMLFormElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  // Owners pass editable form values. Transient selections and request IDs stay outside the draft.
  const values = JSON.stringify(draft);
  const initialValues = useRef(values);
  useInterfaceReloadGuard(values !== initialValues.current, title, busy);
  useLayoutEffect(() => {
    // ModalDialog opens in its layout effect. React's mount-time autoFocus runs while it is still closed.
    form.current?.querySelector<HTMLElement>('[data-editor-focus]')?.focus({ preventScroll: true });
  }, [step]);
  async function handleSubmit(event: FormEvent) {
    event.preventDefault(); if (busy) return;
    setBusy(true); setError('');
    try { await submit(); onSave(); } catch (cause) { setError(String(cause)); } finally { setBusy(false); }
  }
  return <ModalDialog className="project-editor-layer" aria-labelledby={titleId} busy={busy} onClose={onClose}>
    <form ref={form} className="project-dialog project-form project-editor-panel" onSubmit={handleSubmit} aria-busy={busy}>
      <PanelHeader>{titleHelp ? <div className="project-registration-heading"><h2 id={titleId}>{title}</h2>{titleHelp}</div> : <h2 id={titleId}>{title}</h2>}
        <CloseButton aria-label={tr('close')} disabled={busy} onClick={onClose} />
      </PanelHeader>
      <div className="project-editor-scroll">
        <fieldset className="project-editor-fields" disabled={busy}>{children}</fieldset>
      </div>
      <footer className="project-editor-footer">
        {error && <CollaborationErrorNotice language={language} error={error}/>}
        <div className="project-actions"><Button disabled={busy} onClick={onClose}>{tr('cancel')}</Button>
          <Button variant="primary" type="submit" disabled={busy}>{submitLabel ?? tr('save')}</Button></div>
      </footer>
    </form>
    {/* Custom titlebar buttons in the workbench are inert while a native dialog is open. */}
    <div className="project-editor-window-controls"><WindowControls language={language} /></div>
  </ModalDialog>;
}
