import { useState } from 'react';
import { Button, ModalDialog } from '../../ui-components';
import { t, type UiLanguage } from '../../i18n';

export function ConfirmRemoval({ label, name, language, disabled, remove }: {
  label: string; name: string; language: UiLanguage; disabled?: boolean; remove(): void | Promise<void>;
}) {
  const [open,setOpen]=useState(false);
  const question=language==='zh-CN' ? '确认移除「'+name+'」？' : 'Remove “'+name+'”?';
  return <>
    <Button variant="danger" disabled={disabled} onClick={()=>setOpen(true)}>{label}</Button>
    {open && <ModalDialog className="achbit-gui-text-dialog-backdrop" aria-label={question} onClose={()=>setOpen(false)}>
      <section className="achbit-gui-text-dialog">
        <header><h2>{question}</h2></header>
        <footer><Button autoFocus onClick={()=>setOpen(false)}>{t(language,'agent.session.cancel')}</Button>
          <Button variant="danger" onClick={()=>{setOpen(false);void remove();}}>{label}</Button></footer>
      </section>
    </ModalDialog>}
  </>;
}
