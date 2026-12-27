import { Activity } from 'react';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import type { ConversationHost } from '../../src/components/local-agent/ConversationHost';
import { ResourceTree } from '../../src/components/local-agent/ResourceTree';
import { UiPluginsProvider } from '../../src/ui-plugins/UiPlugins';

// Activity disconnects and reconnects effects on the same tree, even in a
// production fixture where StrictMode doesn't replay the initial mount.
export function mountReaderTreeReplay(container: HTMLElement, host: ConversationHost) {
  const root = createRoot(container);
  const errors: string[] = [];
  window.addEventListener('error', event => errors.push(event.message));
  window.addEventListener('unhandledrejection', event => errors.push(String(event.reason)));
  let generation = 0;
  let blocked = false;
  const release: (() => void)[] = [];
  host.resources = {
    ...host.resources,
    async listResourceRoots(session, signal) {
      await Promise.resolve();
      signal?.throwIfAborted();
      if (session === 'offline') throw new Error('sample_directory_offline');
      return [{ kind: 'directory', category: 'project', name: session, resource: { workspaceId: session, logicalPath: '' } }];
    },
    async listResourceDirectory(session, _, signal) {
      if (blocked) {
        await new Promise<void>(done => release.push(done));
        if (session.endsWith('0')) signal?.throwIfAborted();
        return [{ kind: 'file', name: 'stale', resource: { workspaceId: session, logicalPath: 'stale' } }];
      }
      return [session + '.md', '阅读指南-Guide-v2.md'].map(name => ({
        kind: 'file' as const, name, resource: { workspaceId: session, logicalPath: name },
      }));
    },
    async watchResources() {},
  };
  const render = (mode: 'visible' | 'hidden', count: number) => flushSync(() => root.render(
    <UiPluginsProvider>
      <Activity mode={mode}>
        {Array.from({ length: count }, (_, i) => {
          const id = 'tree-' + generation + '-' + i;
          return <div key={id} style={{ display: 'flex', height: 140, width: 300 }}>
            <ResourceTree sessionId={id} visible language="en-US" openTarget={() => {}}
              activeTarget={{ kind: 'workspace', workspaceId: id, logicalPath: id + '.md' }} />
          </div>;
        })}
        <div style={{ display: 'flex', height: 140 }}>
          <ResourceTree key={'offline-' + generation} sessionId="offline" visible language="en-US" openTarget={() => {}} />
        </div>
      </Activity>
    </UiPluginsProvider>,
  ));
  const replay = (count: number) => {
    render('hidden', count);
    render('visible', count);
  };
  Object.assign(window, { treeReplay: {
    errors,
    start(count: number, delay: boolean) {
      generation++;
      blocked = delay;
      render('visible', count);
      if (!delay) replay(count);
      return generation;
    },
    pending: () => release.length,
    resume(count: number) {
      replay(count);
      blocked = false;
      release.splice(0).forEach(done => done());
    },
  } });
  render('visible', 0);
}
