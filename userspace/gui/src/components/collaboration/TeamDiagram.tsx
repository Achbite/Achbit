import {useId, useLayoutEffect, useRef, useState} from 'react';
import {Button} from '../../ui-components';
import type {projectText} from './projectView';
import {teamLayout, edgePath, type Link, type DiagramNode} from './teamRelations';
import './teamGraph.css';

type Tr = ReturnType<typeof projectText>;

export function Diagram({nodes,links,reporting,tr,focus,select,disabled,chosen}:{
  nodes:DiagramNode[]; links:Link[]; reporting:Link[]; tr:Tr; focus:number; select:(index:number)=>void;
  disabled:(index:number)=>boolean; chosen:(index:number)=>boolean;
}) {
  const frame=useRef<HTMLDivElement>(null);
  const [width,setWidth]=useState(490);
  const id=useId().replace(/[^a-zA-Z0-9_-]/g,'');
  useLayoutEffect(()=>{
    const observer=new ResizeObserver(([entry])=>{if(entry) setWidth(entry.contentRect.width)});
    observer.observe(frame.current!);
    return ()=>observer.disconnect();
  },[]);
  const map=teamLayout(width,nodes.length,reporting);
  const pair=(a:number,b:number)=>[Math.min(a,b),Math.max(a,b)].join('-');
  const reports=new Set(links.filter(l=>!l.contact).map(l=>pair(l.from,l.to)));
  return <div className="team-graph-frame" ref={frame} style={{height:map.height}}>
    <svg aria-hidden="true" width="100%" height={map.height}>
      <defs>{['report','contact'].map(kind=><marker key={kind} id={id+kind} markerUnits="userSpaceOnUse"
        markerWidth="13" markerHeight="13" refX="10" refY="6" orient="auto-start-reverse">
        <path d="M2 1.5L10 6L2 10.5" className={'team-line '+kind}/>
      </marker>)}</defs>
      {links.map(edge=>{
        const {from,to,contact,both}=edge;
        const key=pair(from,to);
        const kind=contact?'contact':'report';
        const marker='url(#'+id+kind+')';
        const offset=map.paths && contact && reports.has(key);
        return <path d={edgePath(map,edge)} key={kind+key} className={'team-line '+kind}
          transform={offset ? (key.startsWith('0-') ? 'translate(14 0)':'translate(0 10)') : undefined}
          strokeDasharray={contact?both?'5 6':'2 5':undefined}
          markerStart={from>to || both ? marker:undefined} markerEnd={from<to || both ? marker:undefined}
          opacity={focus<0 || from===focus || to===focus ? 1 : .2}/>;
      })}
    </svg>
    {nodes.map(({member:m,label},i)=>{
      const [x,y]=map.nodes[i]!;
      const subtitle=i===0 ? tr('mainConversation') : m.registrationDefaults?.name || m.registrationId || tr('bindLater');
      return <Button key={m.id} className="team-map-node" aria-pressed={chosen(i)} data-main={i===0 || undefined}
        disabled={disabled(i)} data-focus={focus===i} style={{left:x!,top:y!,width:map.half*2}} onClick={()=>select(i)}
        title={m.name+' · '+subtitle}>
        <strong>{label} {m.name}</strong>
        <small>{subtitle}</small>
      </Button>;
    })}
  </div>;
}
