import {useState} from 'react';
import type {CollaborationTemplateMember as Role} from '@achbit/protocol';
import {Button} from '../../ui-components';
import {Diagram} from './TeamDiagram';
import {teamLinks, type DiagramNode} from './teamRelations';
import type {projectText} from './projectView';

type Props = {
  roles: Role[];
  selected: Role;
  managers: Role[];
  tr: ReturnType<typeof projectText>;
  select(id:string):void;
  reportTo(id?:string):void;
  connect(id:string, enabled:boolean):void;
};

export function TemplateGraph({roles,selected,managers,tr,select,reportTo,connect}:Props) {
  const [mode,setMode] = useState<'node'|'manager'|'contacts'>('node');
  // The main conversation is implicit in reusable templates. Its ID never enters the draft.
  const nodes: DiagramNode[] = [
    {label:'A',member:{id:'',name:tr('graph.lead'),contacts:[]}},
    ...roles.map((role,index)=>({
      label:index<25 ? String.fromCharCode(66+index) : String(index+2),
      member:{...role, name:role.name || tr('newRole',{n:index+1}), contacts:role.contacts ?? []},
    })),
  ];
  const links=teamLinks(nodes,{},'reporting');
  roles.forEach((role,i)=>{if(!role.managerId) links.push({from:i+1,to:0,contact:false,both:false});});
  const focus=roles.findIndex(role=>role.id===selected.id)+1;
  function chosen(i:number) {
    if (mode==='manager') return (selected.managerId ?? '')===nodes[i]!.member.id;
    if (mode==='node') return i===focus;
    const peer=nodes[i]!.member;
    return !!selected.contacts?.includes(peer.id) && peer.contacts.includes(selected.id);
  }
  function disabled(i:number) {
    if (mode==='manager') return i>0 && !managers.some(m=>m.id===nodes[i]!.member.id);
    return !i || (mode==='contacts' && i===focus);
  }
  function click(i:number) {
    const key=nodes[i]!.member.id;
    if (mode==='node') select(key);
    if (mode==='manager') reportTo(key || undefined);
    if (mode==='contacts') connect(key,!chosen(i));
  }
  return <div className="team-graph template-graph">
    <div className="team-graph-tabs">
      <Button size="compact" aria-pressed={mode==='node'} onClick={()=>setMode('node')}>{tr('pickNode')}</Button>
      <Button size="compact" aria-pressed={mode==='manager'} onClick={()=>setMode('manager')}>{tr('reportsTo')}</Button>
      <Button size="compact" aria-pressed={mode==='contacts'} onClick={()=>setMode('contacts')}>{tr('mutualContacts')}</Button>
    </div>
    <div className="team-graph-legend">
      <span><b>⟶</b> {tr('reportsTo')}</span><span><b>⤎⤏</b> {tr('mutualContacts')}</span>
    </div>
    {mode!=='node' && <small>{nodes[focus]?.member.name} · {tr(mode==='manager'?'graph.pickManager':'graph.pickContacts')}</small>}
    <div className="team-graph-scroll">
      <Diagram nodes={nodes} tr={tr} links={links} reporting={links} select={click} focus={focus} disabled={disabled} chosen={chosen}/>
    </div>
  </div>;
}
