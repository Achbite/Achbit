import { createContext, useLayoutEffect, useRef, useState, type MouseEvent, type ReactNode } from 'react';
import type { SessionProjection } from '@achbit/protocol';
import { t, type UiLanguage } from '../../i18n';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { openDirectory, openFixedArtifact, openPreferredFile } from './fileOpening';
import { useConversationHost, type ConversationHost } from './ConversationHost';
import { documentFormat, imageMediaType, needsBinaryProbe, workspaceResourceLink } from './documentResources';
import { artifactLinkId, bindLocalTarget, parseLocalTarget, relativeToDocument, resolveLinkRoots, resolveLocalTargets, type ResolvedLocalTarget, type SourcePosition } from './resourceLinks';
import { requestReader, type ReaderTarget } from './readerState';
import type { ResourceReference } from '../../services/conversationResources';
import { getLocalAgentProjection } from '../../services/localAgentApi';
import { ResourceLinkChoices } from './ResourceLinkChoices';

export const ConversationBodyLinkScope = createContext<((event: MouseEvent<HTMLElement>) => void) | null>(null);

type FileIntent = 'open' | 'locate';

export async function openBoundResource(host: ConversationHost, sessionId: string, workspaceId: string,
  logicalPath: string, position: SourcePosition | undefined, current: () => boolean, openReader: (target: ReaderTarget) => void,
  intent: FileIntent = 'open', mediaType?: string) {
  if (!current()) return;
  const probe = intent === 'open' && !!host.locatePath && needsBinaryProbe(logicalPath, mediaType);
  const resource = await host.resolveResource(sessionId, workspaceId, logicalPath, probe);
  if (current()) return openResolvedResource(host, { ...position, ...resource, workspaceId, logicalPath }, openReader, intent, mediaType);
}

async function openResolvedResource(host: ConversationHost, resource: ResolvedLocalTarget, openReader: (target: ReaderTarget) => void,
  intent: FileIntent, mediaType?: string) {
  const { workspaceId, logicalPath, line, column } = resource;
  if (intent === 'locate' || resource.kind === 'directory') return openDirectory(host, resource.path);
  const documentOnly = documentFormat(logicalPath, mediaType) === 'pdf' || !!imageMediaType(logicalPath);
  return openPreferredFile(host, resource.path, { kind: 'workspace', workspaceId, logicalPath, canonicalPath: resource.path, line, column,
    ...(mediaType && { mediaType }), ...(resource.fragment && { fragment: resource.fragment }) }, openReader, { line, column }, documentOnly, resource.binary);
}

type ReaderLinkSource = { sessionId: string; document: { path?: string; reference?: ResourceReference } };

type WindowLinkSource = { sessionId: string; resolveProjection?(): Promise<SessionProjection>; absoluteOnly?: boolean };
export function useConversationBodyLinks(source: SessionProjection | ReaderLinkSource | WindowLinkSource | null, language: UiLanguage,
  setError: (message: string | null) => void, revealUnbound = false) {
  const host = useConversationHost();
  const document = source && 'document' in source ? source.document : null;
  const projection = source && 'workspaceBindings' in source ? source : null;
  const requestId = useRef(0);
  const [choices, setChoices] = useState<{ sessionId: string; id: number; intent: FileIntent; targets: ResolvedLocalTarget[] } | null>(null);
  useLayoutEffect(() => {
    setChoices(null);
    return () => { requestId.current++; };
  }, [source?.sessionId, document?.path, document?.reference?.logicalPath]);

  const failure = (id: number, error: unknown, path?: string) => {
    const message = error instanceof Error ? error.message : String(error);
    if (id === requestId.current) setError(path ? [t(language, 'agent.link.unableToOpen'), path, message].join('\n') : message);
  };
  const open = (event: MouseEvent<HTMLElement>) => {
    if (!source || event.defaultPrevented || (event.button !== 0 && event.button !== 1)) return;
    const anchor = event.target instanceof Element ? event.target.closest<HTMLAnchorElement>('a[href], a[data-artifact-link]') : null;
    if (!anchor || !event.currentTarget.contains(anchor)) return;
    const href = anchor.getAttribute('data-artifact-link') ?? anchor.getAttribute('href') ?? '';
    if (!href.trim()) { event.preventDefault(); return; }
    return navigateHref(href, 'open', event);
  };
  const navigateHref = (href: string, intent: FileIntent, event?: MouseEvent<HTMLElement>) => {
    if (!source) return;
    const artifactId = artifactLinkId(href);
    const local = parseLocalTarget(href, true, !!document);
    const resource = workspaceResourceLink(href);
    if (!local && !resource && !artifactId && !/^https?:\/\//i.test(href)) return;
    event?.preventDefault();
    if (intent === 'locate' && (!host.locatePath || (!local && !resource && !artifactId))) return;
    const id = ++requestId.current;
    const { sessionId } = source;
    const current = () => id === requestId.current;
    const show = (target: ReaderTarget) => requestReader(sessionId, target);
    setChoices(null);
    setError(null); // Withdraw the previous click's feedback; the new Host operation has not completed.
    const displayed = useLocalAgentStore.getState().projection;
    const navigate = async () => {
      const owner = projection ?? (displayed?.sessionId === sessionId ? displayed :
        'resolveProjection' in source && source.resolveProjection && (local || artifactId) ? await source.resolveProjection() : null);
      if (id !== requestId.current) return;
      if (local) {
        if (!local.absolute && 'absoluteOnly' in source && source.absoluteOnly) {
          throw new Error(language === 'zh-CN' ? '此消息没有可确认的相对路径起点。' : 'The original folder for this relative path is unavailable.');
        }
        const reference = document?.reference;
        let target = local;
        if (document && !local.absolute) {
          const path = document.path ?? (reference && (await host.resources.resolveResourceReference(sessionId, reference)).path);
          if (!path) throw new Error('The document has no local directory.');
          target = relativeToDocument(local, path);
        }
        const workspaces = new Set(owner?.workspaceBindings.map(binding => binding.workspaceId));
        for (const message of owner?.messages ?? []) {
          for (const ref of message.filesystemReferences) workspaces.add(ref.workspaceId);
        }
        if (reference && 'workspaceId' in reference) workspaces.add(reference.workspaceId);
        else if (!owner) {
          const accessible = await host.resources.listResourceRoots(sessionId);
          for (const entry of accessible) {
            if (entry.kind !== 'file' && 'workspaceId' in entry.resource) workspaces.add(entry.resource.workspaceId);
          }
        }
        const roots = await resolveLinkRoots(target, workspaces, async workspaceId =>
          (await host.resolveResource(sessionId, workspaceId, '.')).path);
        if (id !== requestId.current) return;
        if (revealUnbound && target.absolute && !bindLocalTarget(target, roots)) {
          if (!host.locatePath) throw new Error('Manual file location requires the desktop Host.');
          return host.locatePath(target.path);
        }
        // For ambiguous relative links, resolve candidate identities first. Only
        // the chosen file may be inspected, never all matching workspaces.
        const probe = intent === 'open' && !!host.locatePath && needsBinaryProbe(target.path);
        const single = target.absolute || roots.length === 1;
        const targets = await resolveLocalTargets(target, roots, (workspaceId, path) =>
          host.resolveResource(sessionId, workspaceId, path, single && probe));
        if (!current()) return;
        if (targets.length > 1) setChoices({ sessionId, id, targets, intent });
        else if (probe && !single && targets[0].kind === 'file') {
          const item = targets[0];
          await openBoundResource(host, sessionId, item.workspaceId, item.logicalPath, item, current, show, intent);
        } else await openResolvedResource(host, targets[0], show, intent);
      } else if (resource) {
        await openBoundResource(host, sessionId, resource.workspaceId, resource.logicalPath, resource, current, show, intent);
      } else if (artifactId) {
        const exact = (items: SessionProjection['artifacts']) =>
          items.find(item => item.sessionId === sessionId && item.artifactId === artifactId);
        const artifact = exact(owner?.artifacts ?? []) ?? exact((await getLocalAgentProjection(sessionId)).artifacts);
        if (id !== requestId.current) return;
        if (!artifact) throw new Error(t(language, 'reader.artifactMissing'));
        const bound = artifact.workspaceId && artifact.logicalPath
          ? { workspaceId: artifact.workspaceId, logicalPath: artifact.logicalPath }
          : workspaceResourceLink(artifact.uri ?? '');
        if (intent === 'open' && artifact.contentMode === 'fixed') {
          await openFixedArtifact(host, sessionId, artifact, document ? 'document' : 'delivery', show, current);
        } else if (bound) {
          await openBoundResource(host, sessionId, bound.workspaceId, bound.logicalPath, undefined, current, show, intent, artifact.contentType);
        } else if (intent === 'open' && artifact.uri && /^https?:\/\//i.test(artifact.uri)) await host.openExternalLink(artifact.uri);
        else throw new Error(t(language, 'reader.artifactMissing'));
      } else await host.openExternalLink(href);
    };
    return navigate().catch(error => failure(id, error, local?.path));
  };
  const selection = choices && choices.sessionId === source?.sessionId && <ResourceLinkChoices
    language={language} targets={choices.targets} onClose={() => setChoices(null)}
    onSelect={target => {
      setChoices(null);
      if (choices.id !== requestId.current) return;
      void openBoundResource(host, choices.sessionId, target.workspaceId, target.logicalPath, target,
        () => choices.id === requestId.current, resolved => requestReader(choices.sessionId, resolved), choices.intent)
        .catch(error => failure(choices.id, error, target.path));
    }} />;
  return { open, selection, showInFolder: (href: string) => navigateHref(href, 'locate') };
}

/** Read links in the source Achbit conversation without mounting a second message renderer. */
export function ConversationReadingLinks({ sessionId, language, absoluteOnly, children }: {
  sessionId: string; language: UiLanguage; absoluteOnly?: boolean; children: ReactNode;
}) {
  const [error, setError] = useState<string | null>(null);
  useLayoutEffect(() => setError(null), [sessionId]);
  const links = useConversationBodyLinks({ sessionId, absoluteOnly }, language, setError, true);
  return <ConversationBodyLinkScope.Provider value={links.open}>{children}
    {error && <p role="alert" className="agent-tasks__error">{error}</p>}
    {links.selection}
  </ConversationBodyLinkScope.Provider>;
}
