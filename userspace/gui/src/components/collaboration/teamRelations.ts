import type { CollaborationMember, CollaborationSnapshot } from '@achbit/protocol';
import { projectRoster } from './projectView';

export type Layer = 'reporting' | 'direct' | 'delegation';
export type Link = { from:number; to:number; both:boolean; contact:boolean };
export type TeamNode = { member:CollaborationMember; label:string };

// Role IDs, including the coordinator acting as planner, survive renames.
// The letters are local diagram labels and never serve as routing addresses.
export function teamNodes(snapshot:CollaborationSnapshot): TeamNode[] {
  const {lead, members} = projectRoster(snapshot);
  const team=lead?.classicTeam;
  const order=team ? [team.plannerId,...team.workerIds,team.reviewerId] : [];
  const rank=(m:CollaborationMember)=>{
    const index=order.indexOf(m.id);
    return index<0 ? order.length : index;
  };
  members.sort((a,b)=>rank(a)-rank(b) || a.id.localeCompare(b.id));
  return (lead ? [lead,...members] : members).map((member,i)=>({
    member, label:i<26 ? String.fromCharCode(65+i) : String(i+1)
  }));
}

export type DiagramNode = {
  label: string;
  member: Pick<CollaborationMember,'id'|'name'|'managerId'|'contacts'|'registrationDefaults'> & {registrationId?:string};
};

export function teamLinks(nodes:DiagramNode[], snapshot:Pick<CollaborationSnapshot,'teamRelations'|'teamRoutes'>, layer:Layer) {
  const index=new Map(nodes.map(({member},i)=>[member.id,i]));
  const links=new Map<string,Link>();
  function connect(from:string,to:string,both=false,contact=false) {
    const a=index.get(from), b=index.get(to);
    if(a===undefined || b===undefined || a===b) return;
    const key=[contact,Math.min(a,b),Math.max(a,b)].join('/');
    const prev=links.get(key);
    if(prev && prev.from===b) prev.both=true;
    else if(!prev) links.set(key,{from:a,to:b,both,contact});
  }
  if(layer==='reporting') {
    if (snapshot.teamRelations) {
      for(const edge of snapshot.teamRelations) {
        const contact=edge.kind==='contact';
        connect(edge.from,edge.to,contact && edge.mutual,contact);
      }
    } else {
      // Older Hosts expose declarations only. Never infer permission to send from them.
      for(const {member:m} of nodes) if(m.managerId) connect(m.id,m.managerId);
      for(const {member:m} of nodes) for(const peer of m.contacts) connect(m.id,peer,false,true);
    }
  } else for(const route of snapshot.teamRoutes ?? []) {
    if(layer==='direct' ? route.question : route.delegate) connect(route.from,route.to);
  }
  return [...links.values()];
}

// Ports lie outside the node bounds so arrowheads remain visible at narrow widths.
export function smallMap(width:number,count:number) {
  const w=Math.max(310,width), mid=w/2, half=Math.min(87,Math.floor((w-58)/4));
  const left=Math.max(half+5, w*.21), right=w-left;
  const nodes=[[mid,137],[left,31],[right,31],[mid,243]];
  const paths:Record<string,string>={
    '01':'M'+(mid-half*.34)+' 99 L'+(left+half*.42)+' 69',
    '02':'M'+(mid+half*.34)+' 99 L'+(right-half*.42)+' 69',
    '03':'M'+mid+' 175 V205',
    '12':'M'+(left+half+8)+' 31 H'+(right-half-8),
    '13':'M'+(left-half*.5)+' 69 V225 Q'+(left-half*.5)+' 243 '+(left-half*.5+18)+' 243 H'+(mid-half-8),
    '23':'M'+(right+half*.5)+' 69 V225 Q'+(right+half*.5)+' 243 '+(right+half*.5-18)+' 243 H'+(mid+half+8),
  };
  if(count===2) {
    nodes[1]=[mid,31];
    paths['01']='M'+mid+' 99 V69';
  }
  return {width:w,half,nodes,paths,height:count<4 ? 170 : 275};
}

// Keep the compact four-role layout. Wider hierarchies grow down the page,
// with spare space above rows and at the sides for cross-branch routes.
export function teamLayout(width:number, count:number, reporting:Link[]) {
  if(count<=4) {
    const map=smallMap(width,count);
    return {...map,nodes:map.nodes.slice(0,count),height:count===1?170:map.height};
  }
  const w=Math.max(310,width);
  const columns=Math.max(2,Math.floor((w-32)/164));
  const half=Math.min(85,Math.floor(((w-36)/columns-22)/2));
  const nodes:number[][]=[];
  const children=Array.from({length:count},()=>[] as number[]);
  const roots=new Set(children.keys());
  for(const edge of reporting) if(!edge.contact) {
    children[edge.to]!.push(edge.from);
    roots.delete(edge.from);
  }
  const remaining=new Set(children.keys());
  let level=[...roots];
  let y=45;
  while(remaining.size) {
    if(!level.length) level=[remaining.values().next().value!];
    const next:number[]=[];
    for(let i=0;i<level.length;i+=columns) {
      const row=level.slice(i,i+columns);
      row.forEach((index,j)=>{
        nodes[index]=[18+(w-36)*(j+.5)/row.length,y];
        remaining.delete(index);
        for(const child of children[index]!) if(remaining.has(child)) next.push(child);
      });
      y+=112;
    }
    level=next;
  }
  return {width:w,height:y-58,nodes,half,paths:null};
}

export function edgePath(layout:ReturnType<typeof teamLayout>, edge:Link) {
  const {from,to,contact}=edge;
  const a=Math.min(from,to), b=Math.max(from,to);
  if(layout.paths) return layout.paths[String(a)+String(b)]!;
  const [x,y]=layout.nodes[a]! as [number,number];
  const [u,v]=layout.nodes[b]! as [number,number];
  const lane=(a*7+b*3)%5;
  const sign=Math.sign(v-y);
  if(y===v) {
    const direction=Math.sign(u-x);
    const neighbor=!layout.nodes.some(([cx,cy])=>cy===y && cx!==undefined && cx>Math.min(x,u) && cx<Math.max(x,u));
    if(neighbor) {
      // Use the gap between siblings, leaving the space above them for reporting lines.
      const inset=direction*(layout.half+3);
      return `M${x+inset} ${y} H${u-inset}`;
    }
    const gap=39+lane*3;
    const inset=direction*Math.round(layout.half*.42);
    return `M${x+inset} ${y+32} V${y+gap} H${u-inset} V${v+32}`;
  }
  // Spread incoming arrows across the target instead of stacking every head at its center.
  const shift=layout.half*(contact ? .34 : -.12);
  const spread=layout.half*(u-x)/layout.width*.84;
  const ax=Math.round(x+shift+spread), bx=Math.round(u+shift-spread);
  const start=y+sign*34,end=v-sign*34;
  if(Math.abs(v-y)===112) {
    const mid=(y+v)/2+(contact?7:-6);
    return `M${ax} ${start} C${ax} ${mid} ${bx} ${mid} ${bx} ${end}`;
  }
  const side=x+u<layout.width ? 5+lane*2 : layout.width-5-lane*2;
  const gap=sign*(44+lane*3);
  return `M${ax} ${start} V${y+gap} H${side} V${v-gap} H${bx} V${end}`;
}

export type LinkDraft = {
  base:CollaborationMember;
  managerId?:string;
  contacts: Map<string,{revision:number;enabled:boolean}>;
};

export function changedMember(draft:LinkDraft) {
  const contacts=new Set(draft.base.contacts);
  for(const [id,change] of draft.contacts) {
    if(change.enabled) contacts.add(id);
    else contacts.delete(id);
  }
  return {...draft.base,managerId:draft.managerId,contacts:[...contacts]};
}

export function previewLinks(nodes:TeamNode[],links:Link[],draft:LinkDraft) {
  const source=nodes.findIndex(n=>n.member.id===draft.base.id);
  if(source<0) return links;
  const result=links.filter(link=>{
    if(!link.contact) return link.from!==source;
    if(link.from!==source && link.to!==source) return true;
    return !draft.contacts.has(nodes[link.from===source?link.to:link.from]!.member.id);
  });
  nodes.forEach(({member},i)=>{
    if(member.id===draft.managerId) result.push({from:source,to:i,contact:false,both:false});
    if(draft.contacts.get(member.id)?.enabled) result.push({from:source,to:i,contact:true,both:true});
  });
  return result;
}
