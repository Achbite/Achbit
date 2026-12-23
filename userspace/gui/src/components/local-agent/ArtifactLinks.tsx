import { whenPreviewVisible } from './visibleImageReads';
import { Button, DisclosureSummary } from '../../ui-components';
import { useUiOwner } from '../../ui-ownership/useUiOwner';
import { useLocalAgentStore } from '../../state/localAgentStore';
import { t } from '../../i18n';
import { useUiLanguage } from '../../useUiLanguage';
import React from 'react';
import type { ArtifactProjection } from '@achbit/protocol';
import { isUnpreviewableBinary, workspaceResourceLink } from './documentResources';
import { openBoundResource } from './useConversationBodyLinks';
import { FileLocationMenu } from './FileLocationMenu';
import { requestReader, isArchivedHtml } from './readerState';
import { openFixedArtifact } from './fileOpening';
import { useConversationHost } from './ConversationHost';
import AchbitShellIcon from '../shared/AchbitShellIcon';
import { ImageReview } from './ImageReview';

type ArtifactLinkLocation = 'outputs' | 'conversation' | 'shortcuts' | 'agent';
export function ArtifactLinks({ artifacts, onOpen, location }: {
  artifacts: readonly ArtifactProjection[];
  onOpen?(workspaceId: string, logicalPath: string): Promise<void>;
  location: ArtifactLinkLocation;
}) {
  const identity = useUiOwner('conversation.artifacts', undefined, { location });
  const host = useConversationHost();
  const language = useUiLanguage();
  const [error, setError] = React.useState<string | null>(null);
  const [menu, setMenu] = React.useState<{ x: number; y: number; artifact: ArtifactProjection;
    resource: { workspaceId: string; logicalPath: string } } | null>(null);
  const menuAnchor = React.useRef<HTMLButtonElement>(null);
  const sequence = React.useRef(0);
  const owner = artifacts[0]?.sessionId;
  React.useLayoutEffect(() => {
    setMenu(null);
    return () => { sequence.current++; };
  }, [owner]);
  function run(action: (current: () => boolean) => Promise<void>) {
    const id = ++sequence.current, current = () => sequence.current === id;
    setError(null);
    void action(current).catch(reason => { if (current()) setError(reason instanceof Error ? reason.message : String(reason)); });
  }
  return <div className="document-artifacts document-artifacts--compact">
    {artifacts.map((artifact) => {
      const fixed = artifact.contentMode === 'fixed';
      const resource = artifact.workspaceId && artifact.logicalPath
        ? { workspaceId: artifact.workspaceId, logicalPath: artifact.logicalPath }
        : workspaceResourceLink(artifact.uri ?? '');
      const external = /^https?:\/\//i.test(artifact.uri ?? '') ? artifact.uri : null;
      const imagePreview = artifact.contentType.startsWith('image/') && fixed
        && !isUnpreviewableBinary(resource?.logicalPath ?? '', artifact.contentType);
      const context = resource ? (event: React.MouseEvent<HTMLButtonElement>) => {
        event.preventDefault();
        event.stopPropagation();
        menuAnchor.current = event.currentTarget;
        const rect = event.currentTarget.getBoundingClientRect();
        setMenu({ artifact, resource, x: event.clientX || rect.left, y: event.clientY || rect.bottom });
      } : undefined;
      const label = artifact.label.split(/[\\/]/u).at(-1) ?? artifact.label;
      const resourceLocation = artifact.logicalPath ?? artifact.uri ?? artifact.label;
      const title = [isArchivedHtml(artifact) ? t(language, 'reader.openInteractivePreview') : null, resourceLocation,
        formatArtifactTime('updatedAt' in artifact ? String(artifact.updatedAt) : artifact.createdAt)].filter(Boolean).join('\n');
      const trigger = identity.action('open', 'click', { sessionId: artifact.sessionId, artifactId: artifact.artifactId });
      if (imagePreview) return <ArtifactImageLink onContextMenu={context} trigger={trigger} key={artifact.artifactId} artifact={artifact} label={label} title={title} />;
      const content = <><span className="document-artifacts__thumbnail"><AchbitShellIcon name={isArchivedHtml(artifact) || artifact.contentType === 'text/html' ? 'browser' : 'artifact'} /></span><strong>{label}</strong></>;
      return fixed || resource || external ? <Button {...trigger} size="compact" className="achbit-gui-output-item document-artifacts__item" key={artifact.artifactId}
        aria-label={label} title={title} onContextMenu={context}
        onClick={() => run(current => {
          if (fixed) return openFixedArtifact(host, artifact.sessionId, artifact, 'delivery', target => requestReader(artifact.sessionId, target), current);
          if (!resource) return host.openExternalLink(external!);
          return openBoundResource(host, artifact.sessionId, resource.workspaceId, resource.logicalPath, undefined, current,
            target => onOpen ? onOpen(resource.workspaceId, resource.logicalPath) : requestReader(artifact.sessionId, target), 'open', artifact.contentType);
        })}>{content}</Button>
        : <div className="achbit-gui-output-item document-artifacts__item" title={resourceLocation} key={artifact.artifactId}>{content}</div>;
    })}
    {menu && artifacts.includes(menu.artifact) && <FileLocationMenu anchor={menuAnchor} x={menu.x} y={menu.y} close={() => setMenu(null)}
      copy={() => run(() => host.copyText(menu.resource.logicalPath))}
      locate={host.locatePath ? () => run(current => openBoundResource(host, menu.artifact.sessionId, menu.resource.workspaceId,
        menu.resource.logicalPath, undefined, current, () => {}, 'locate')) : undefined} />}
    {error && <p role="alert" className="local-agent__resource-error">{error}</p>}
  </div>;
}

export function ArtifactImageLink({ artifact, label, title, trigger, onContextMenu, className = 'achbit-gui-output-item document-artifacts__item' }: {
  artifact: ArtifactProjection; label: string; title: string; className?: string;
  trigger?: React.ComponentProps<typeof ImageReview>['triggerIdentity'];
  onContextMenu?: React.MouseEventHandler<HTMLButtonElement>;
}) {
  const language = useUiLanguage();
  const runtimeReady = useLocalAgentStore(state => state.runtimeReady);
  const host=useConversationHost();
  const button = React.useRef<HTMLButtonElement>(null);
  const [url,setUrl]=React.useState('');
  const [error,setError]=React.useState<string|null>(null);
  React.useEffect(()=>{
    if (!runtimeReady || !button.current) return;
    const controller=new AbortController();let release:(()=>void)|undefined;
    setUrl('');setError(null);
    const unobserve = whenPreviewVisible(button.current, () => host.loadImage(artifact.sessionId,`artifact://${artifact.artifactId}`,controller.signal).then((result)=>{
      if(controller.signal.aborted){result.release?.();return;}release=result.release;setUrl(result.url);
    }).catch((reason:unknown)=>{if(!controller.signal.aborted)setError(String(reason));}));
    return ()=>{unobserve();controller.abort();release?.();};
  },[artifact.sessionId,artifact.artifactId,host,runtimeReady]);
  const failed = () => setError(t(language, 'content.image.decodeError'));
  return <ImageReview onContextMenu={onContextMenu} triggerRef={button} triggerIdentity={trigger} source={error ? undefined : url || undefined} alt={label}
    className={className} title={error ?? title} onError={failed}>
    <span className="document-artifacts__thumbnail">{error ? <span role="alert" title={error}>!</span>
      : url ? <img className="document-artifact-image" decoding="async" src={url} alt="" onError={failed} />
      : <span aria-label={t(language, 'reader.imageLoading')}><AchbitShellIcon name="artifact" /></span>}</span>
    <strong>{label}</strong>
  </ImageReview>;
}

function formatArtifactTime(value: string): string {
  const date = new Date(/^\d+$/u.test(value) ? Number(value) : value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

/** Hidden shortcuts do not fetch thumbnails. Retain them after the first opening. */
export function ArtifactShortcuts({ title, ...props }: React.ComponentProps<typeof ArtifactLinks> & { title: string }) {
  const [opened, setOpened] = React.useState(false);
  return <details className="conversation-artifact-shortcuts" onToggle={event => {
    if (event.currentTarget.open) setOpened(true);
  }}>
    <DisclosureSummary>{title}</DisclosureSummary>
    {opened && <ArtifactLinks {...props} />}
  </details>;
}
