// Only the Host transport is substituted. Editors, reload guards and submit events are the production paths.
import React, { useState } from 'react';
import type { Root } from 'react-dom/client';
import type { CollaborationMember, CollaborationSnapshot, CollaborationTemplate } from '@achbit/protocol';
import { AgentRegistry } from '../../src/components/collaboration/AgentRegistry';
import { CollaborationSettings } from '../../src/components/collaboration/CollaborationSettings';
import { DispatchEditor, DutyEditor, MemberEditor } from '../../src/components/collaboration/ProjectEditors';
import { MessageReviewRules } from '../../src/components/collaboration/ProjectGovernance';
import { ProjectWorkspace } from '../../src/components/collaboration/ProjectWorkspace';
import { MemberModelControl } from '../../src/components/collaboration/MemberModelControl';
import { TemplateLibrary } from '../../src/components/collaboration/TemplateLibrary';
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
    members: [{ id: 'role', name: member.name, registrationId: member.registrationId },
      { id: 'role2', name: 'Assistant', registrationId: member.registrationId, managerId:'role' }] };
  const registration = { id: 'native', name: 'Achbit', kind: 'native', revision: 1, enabled: true,
    executable: '', model: '', effort: '', networkAccess: false };
  const requests: Array<{action: string; entity?: {eventType?: string}}> = [];
  const message = (sequence: number) => ({sequence, type:'message.sent', scopeSessionId:'session', payload:{},
    category:'communication' as const, createdAt:'2026-12-12T00:00:00Z', summary:'Assignment #'+sequence});
  const bus = Array.from({length:101}, (_,index) => message(index+1));
  let notify: (() => void) | undefined;
  if (view === 'bus') Object.assign(snapshot,{events:bus.slice(-100),hasEarlierEvents:true,throughSequence:101,busEventCount:101});
  if (view === 'policy') snapshot.rules.push({ id:'rule', name:'Notifications', targetId:member.id, enabled:true,
    eventType:'message.sent', source:'event', revision:1, tag:'' });
  let finish: ((success: boolean) => void) | undefined;
  Object.assign(window, { editorFixture: {
    requests, guards: interfaceReloadGuards, refresh: refreshInterface, requestReload: requestInterfaceReload,
    finish: (success: boolean) => finish?.(success),
    append: (count = 1) => {
      for (let i = 0; i < count; i++) bus.push(message(bus.length+1));
      Object.assign(snapshot,{snapshotRevision:'revision-'+bus.length, events:bus.slice(-100), throughSequence:bus.length,busEventCount:bus.length});
      notify?.();
    },
    changeRule: () => {
      snapshot.rules[0]!.revision++;
      snapshot.rules[0]!.name='Updated';
      snapshot.snapshotRevision='edited';
      notify?.();
    },
  } });
  const previousFetch = window.fetch;
  window.fetch = async (input, init) => {
    if (!String(input).endsWith('/conversation/collaboration')) return previousFetch(input, init);
    const command = JSON.parse(String(init?.body));
    const ok = (data: unknown) => Response.json({ ok: true, data });
    if (command.action === 'registry.list') return ok({ registrations: [registration] });
    if (command.action === 'template.list') return ok({ templates: [template] });
    if (command.action === 'project.snapshot') {
      if (command.afterRevision === snapshot.snapshotRevision) return new Promise((resolve, reject) => {
        notify = () => resolve(ok(snapshot));
        const signal = init?.signal;
        if (signal?.aborted) reject(signal.reason);
        else signal?.addEventListener('abort', () => reject(signal.reason), { once: true });
      });
      return ok(snapshot);
    }
    requests.push(command);
    if (command.action === 'rule.preview') return ok({targetId:member.id,eligible:true});
    if (command.action === 'bus.query' || command.action === 'events.read') {
      const limit=command.limit ?? 256;
      const selected = bus.filter(row => command.beforeSequence == null || row.sequence < command.beforeSequence);
      const events = command.beforeSequence == null ? selected.slice(0,limit) : selected.slice(-limit);
      return ok({events,throughSequence:events.at(-1)?.sequence ?? 0,hasEarlierEvents:selected[0] !== events[0]});
    }
    const success = await new Promise<boolean>(resolve => { finish = resolve; });
    return success ? ok(command.entity ?? {}) : Response.json({ ok: false, message: 'fixture save rejected' });
  };
  function Fixture() {
    const [closed, setClosed] = useState(false);
    const close = () => setClosed(true);
    const props = { language, snapshot, onClose: close, onSave: close } as const;
    if (closed) return null;
    switch (view) {
      case 'bus': return <div style={{height:700,maxWidth:460}}>
        <ProjectWorkspace project={{projectId:'project'}} parentSessionId="session" language={language} active/>
      </div>;
      case 'model': return <MemberModelControl language={language} onSave={close} snapshot={snapshot}
          member={{...member,registrationDefaults:{...registration,kind:'pi',model:'sample'}}}/>;
      case 'duty': return <DutyEditor {...props} initial={{ id: 'rule', name: 'Duty', targetId: member.id, enabled: true,
        eventType: 'message.sent', source: 'event', revision: 1, tag: '' }} />;
      case 'member': return <MemberEditor {...props} initial={member}/>;
      case 'dispatch': return <DispatchEditor {...props}/>;
      case 'review': return <MessageReviewRules {...props} refresh={close}/>;
      case 'template': return <TemplateLibrary language={language} active adding={false} endAdding={() => {}}/>;
      case 'apply': return <MemberEditor {...props} initial={{...member,id:'new',revision:0}}/>;
      case 'registration': return <AgentRegistry language={language} active/>;
      case 'policy': return <CollaborationSettings language={language} active team={{projectId:'project',scopeSessionId:'session'}} onBack={close}/>;
      case 'reasoning': return <><button id="before">Before</button><ReasoningControlSettings language={language}/><button id="after">After</button></>;
      default: throw new Error('Unknown editor fixture');
    }
  }
  root.render(<main><Fixture/><InterfaceReloadDialog/></main>);
}
