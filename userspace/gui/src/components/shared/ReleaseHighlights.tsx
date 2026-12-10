import React, { useEffect, useId, useState } from 'react';
import { t, type UiLanguage } from '../../i18n';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useUiLanguage } from '../../useUiLanguage';
import { Button, CloseButton, ModalDialog, UiIcon } from '../../ui-components';
import type { ClaimRestoredUpdate } from '../../services/productUpdates';
import { MarkdownContent } from '../local-agent/BufferedMarkdown';
import { version as packageVersion } from '../../../package.json';
import './releaseHighlights.css';

type Announcement = {
  version: string;
  announcement?: { type: string; locales: Record<UiLanguage, { title: string; summary: string }> };
};

const declarations = import.meta.glob<Announcement>('../../../../../config/ui/release-announcement.json', {
  eager: true, import: 'default',
});
const declaration = Object.values(declarations)[0];
const notes = import.meta.glob<string>('../../../../../docs/releases/*.md', { query: '?raw', import: 'default' });

function releaseCopy(version: string, language: UiLanguage) {
  if (declaration?.version === version && declaration.announcement?.type === 'whats-new') {
    return declaration.announcement.locales[language];
  }
}

export function ReleaseNotesButton({ language, version = packageVersion, compact = false }: {
  language: UiLanguage; version?: string; compact?: boolean;
}) {
  const identity = useUiOwner('product.release-notes');
  const [open, setOpen] = useState(false);
  const [body, setBody] = useState('');
  const [error, setError] = useState('');
  const heading = useId();
  const loadNotes = notes[`../../../../../docs/releases/${version}.md`];
  useEffect(() => {
    if (!open || !loadNotes) return;
    let active = true;
    setBody('');
    setError('');
    void loadNotes().then(markdown => {
      const sections = markdown.split(/^## (English|简体中文)\s*$/m);
      if (active) setBody(sections[sections.indexOf(language === 'zh-CN' ? '简体中文' : 'English') + 1]?.trim() ?? '');
    }, reason => { if (active) setError(String(reason)); });
    return () => { active = false; };
  }, [language, loadNotes, open]);
  if (!loadNotes || !releaseCopy(version, language)) return null;
  const label = t(language, 'productUpdate.highlights.notes');
  return <>
    <Button {...identity.action('open', 'click')} className={compact ? 'release-notice__link' : undefined} size={compact ? 'compact' : 'standard'}
      onClick={() => setOpen(true)}>{label}{compact && <UiIcon name="chevronRight" size={12}/>}</Button>
    {open && <ModalDialog aria-labelledby={heading} className="release-notes-shade" onClose={() => setOpen(false)}>
      <article {...identity.part('notes')} className="release-notes-page">
        <header><h2 id={heading}>{version} · {label}</h2>
          <CloseButton {...identity.action('close', 'click')} aria-label={t(language, 'productUpdate.highlights.closeNotes')} onClick={() => setOpen(false)}/>
        </header>
        <section data-selectable-text aria-busy={!body && !error}>
          {error ? <p role="alert">{error}</p> : <MarkdownContent>{body}</MarkdownContent>}
        </section>
      </article>
    </ModalDialog>}
  </>;
}

export function ReleaseHighlights({ claim }: { claim: ClaimRestoredUpdate | null }) {
  const identity = useUiOwner('product.release-highlights');
  const language = useUiLanguage();
  const heading = useId();
  const [version, setVersion] = useState<string | null>(null);
  const [error, setError] = useState('');
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    if (!claim) return;
    let active = true;
    const firstVisible = () => {
      if (document.visibilityState !== 'visible') return;
      document.removeEventListener('visibilitychange', firstVisible);
      void claim().then(value => { if (active) setVersion(value); }, reason => {
        if (active) setError(String(reason));
      });
    };
    document.addEventListener('visibilitychange', firstVisible);
    firstVisible();
    return () => {
      active = false;
      document.removeEventListener('visibilitychange', firstVisible);
    };
  }, [claim, retry]);
  const copy = version && releaseCopy(version, language);
  if (!error && !copy) return null;
  const dismiss = () => { setVersion(null); setError(''); };
  return <aside {...identity.part('notice')} className="release-notice" data-native-overlay aria-labelledby={heading}
    onKeyDown={event => {
      if (event.key === 'Escape' && !event.defaultPrevented && !event.nativeEvent.isComposing && !event.repeat) {
        event.stopPropagation();
        dismiss();
      }
    }}>
    <header className="release-notice__line">
      <span>{version && <>{t(language, 'productUpdate.highlights.installed')} <span>{version}</span></>}</span>
      <CloseButton {...identity.action('dismiss', 'click')} size="compact" aria-label={t(language, 'productUpdate.highlights.close')} onClick={dismiss}/>
    </header>
    {error ? <><div role="alert"><h2 id={heading}>{t(language, 'productUpdate.highlights.claimError')}</h2>
      <p>{error}</p></div><Button size="compact" onClick={() => { setError(''); setRetry(value => value + 1); }}>
      {t(language, 'productUpdate.highlights.retry')}</Button></> : copy && version && <>
      <div role="status"><h2 id={heading}>{copy.title}</h2><p>{copy.summary}</p></div>
      <div className="release-notice__actions"><ReleaseNotesButton language={language} version={version} compact/></div>
    </>}
  </aside>;
}
