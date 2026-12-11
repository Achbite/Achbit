// Only the Host transport is substituted. Editors, reload guards and submit events are the production paths.
import React, { useState } from 'react';
import type { Root } from 'react-dom/client';
import type { CollaborationMember, CollaborationSnapshot, CollaborationTemplate } from '@achbit/protocol';
import { AgentRegistry } from '../../src/components/collaboration/AgentRegistry';
import { CollaborationSettings } from '../../src/components/collaboration/CollaborationSettings';
import { DispatchEditor, DutyEditor, MemberEditor } from '../../src/components/collaboration/ProjectEditors';
import { MessageReviewRules } from '../../src/components/collaboration/ProjectGovernance';
import { ApplyTemplate, TemplateLibrary } from '../../src/components/collaboration/TemplateLibrary';
import InterfaceReloadDialog from '../../src/components/shared/InterfaceReloadDialog';
import { interfaceReloadGuards, refreshInterface, requestInterfaceReload } from '../../src/services/interfaceReload';
import ReasoningControlSettings from '../../src/components/settings-center/ReasoningControlSettings';

export function mountEditorFixture(root: Root, query: URLSearchParams) {
  const view = query.get('editor');
  const language = query.get('lang') === 'zh-CN' ? 'zh-CN' : 'en-US';
  const member: CollaborationMember = { id: 'member', name: 'Editor', registrationId: 'native', enabled: true, canDelegate: true,
    canBroadcast: false, revision: 1, contacts: [], subscriptions: [] };
  const snapshot: CollaborationSnapshot = { projectId: 'project', scopeSessionId: 'session', snapshotRevision: 'current',
    throughSequence: 0, members: [member], tasks: [], waiting: [], events: [], rules: [],
    reviewRoutes: [{ messageType: 'sample.review', reviewerId: member.id, revision: 1, enabled: true, timeoutSeconds: 300 }] };
  const template: CollaborationTemplate = { id: 'template', name: 'Team', revision: 1,
    members: [{ id: 'role', name: member.name, registrationId: member.registrationId }] };
  const registration = { id: 'native', name: 'Achbit', kind: 'native', revision: 1, enabled: true,
    executable: '', model: '', effort: '', networkAccess: false };
  const requests: Array<{action: string; entity?: {eventType?: string}}> = [];
  let finish: ((success: boolean) => void) | undefined;
  Object.assign(window, { editorFixture: {
    requests, guards: interfaceReloadGuards, refresh: refreshInterface, requestReload: requestInterfaceReload,
    finish: (success: boolean) => finish?.(success),
  } });
  const previousFetch = window.fetch;
  window.fetch = async (input, init) => {
    if (!String(input).endsWith('/conversation/collaboration')) return previousFetch(input, init);
    const command = JSON.parse(String(init?.body));
    const ok = (data: unknown) => Response.json({ ok: true, data });
    if (command.action === 'registry.list') return ok({ registrations: [registration] });
    if (command.action === 'template.list') return ok({ templates: [template] });
    if (command.action === 'project.snapshot') {
      if (command.afterRevision) return new Promise((_, reject) => {
        const signal = init?.signal;
        if (signal?.aborted) reject(signal.reason);
        else signal?.addEventListener('abort', () => reject(signal.reason), { once: true });
      });
      return ok(snapshot);
    }
    requests.push(command);
    const success = await new Promise<boolean>(resolve => { finish = resolve; });
    return success ? ok(command.entity ?? {}) : Response.json({ ok: false, message: 'fixture save rejected' });
  };
  function Fixture() {
    const [closed, setClosed] = useState(false);
    const close = () => setClosed(true);
    const props = { language, snapshot, onClose: close, onSave: close } as const;
    if (closed) return null;
    switch (view) {
      case 'duty': return <DutyEditor {...props} initial={{ id: 'rule', name: 'Duty', targetId: member.id, enabled: true,
        eventType: 'message.sent', source: 'event', revision: 1, tag: '' }} />;
      case 'member': return <MemberEditor {...props} initial={member}/>;
      case 'dispatch': return <DispatchEditor {...props}/>;
      case 'review': return <MessageReviewRules {...props} refresh={close}/>;
      case 'template': return <TemplateLibrary language={language} active adding={false} endAdding={() => {}}/>;
      case 'apply': return <ApplyTemplate {...props}/>;
      case 'registration': return <AgentRegistry language={language} active/>;
      case 'policy': return <CollaborationSettings language={language} active team={{projectId:'project',scopeSessionId:'session'}} onBack={close}/>;
      case 'reasoning': return <><button id="before">Before</button><ReasoningControlSettings language={language}/><button id="after">After</button></>;
      default: throw new Error('Unknown editor fixture');
    }
  }
  root.render(<main><Fixture/><InterfaceReloadDialog/></main>);
}
