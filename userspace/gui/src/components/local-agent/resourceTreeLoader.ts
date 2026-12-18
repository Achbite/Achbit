import { t } from '../../i18n';
import { resourceKey, type ResourceEntry } from '../../services/conversationResources';

export type ResourceTreeNode = { name: string; parentId?: string; entry?: ResourceEntry; children?: ResourceEntry[]; childIds?: string[]; error?: string };

type Child = { id: string; data: ResourceTreeNode };
type DirectoryRead = {
  chinese: boolean;
  currentSignal(): AbortSignal | undefined;
  read(signal: AbortSignal): Promise<ResourceEntry[]>;
  project(children: Child[]): Child[];
};

// Headless Tree shares one pending load with expansion, refresh and reveal.
// An effect restart keeps those subscribers. Resolving their read with [] would
// cache an empty folder and prevent the initial reveal from finding its file.
export async function loadTreeChildren(id: string, { chinese, currentSignal, read, project }: DirectoryRead): Promise<Child[]> {
  // Bind after synchronous mount cleanup so StrictMode needs just one read.
  await Promise.resolve();
  for (;;) {
    const signal = currentSignal();
    if (!signal || signal.aborted) return [];
    try {
      const entries = await read(signal);
      // A transport may still resolve after abort. Retry only while this
      // tree has a replacement signal, never after it has been detached.
      if (signal.aborted) continue;
      if (currentSignal() !== signal) return [];
      return project(treeChildren(id, entries, chinese));
    } catch (error) {
      if (signal.aborted) continue;
      if (currentSignal() !== signal) return [];
      const message = String(error);
      return project([{ id: id + ':error', data: { name: message, error: message } }]);
    }
  }
}

function treeChildren(id: string, children: ResourceEntry[], chinese: boolean): Child[] {
  const language = chinese ? 'zh-CN' : 'en-US';
  const result: Child[] = [];
  const add = (entry: ResourceEntry) => {
    const name = entry.category === 'session' ? (t(language, 'conversation.resourceTreeLoader.sessionFiles')) : entry.name;
    result.push({ id: resourceKey(entry.resource), data: { entry, parentId: id, name, error: entry.error } });
  };
  if (id !== 'root') {
    children.forEach(add);
    return result;
  }
  children.filter(child => child.category === 'project').forEach(add);
  const groups = [
    ['reference', t(language, 'conversation.resourceTreeLoader.referencedFolders')],
    ['attachment', t(language, 'conversation.resourceTreeLoader.attachments')],
    ['resource', t(language, 'conversation.resourceTreeLoader.grantedResources')],
    ['agent', t(language, 'conversation.resourceTreeLoader.agentFiles')],
  ] as const;
  for (const [category, name] of groups) {
    const entries = children.filter(child => child.category === category);
    if (entries.length) result.push({ id: 'group:' + category, data: { name, parentId: id, children: entries } });
  }
  children.filter(child => child.category === 'session').forEach(add);
  return result;
}
