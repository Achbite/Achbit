import { useLayoutEffect, useRef, type RefObject } from 'react';
import type { PreviewPoint } from '../../components/shared/usePreviewMove';
import type { ConversationReaderLayout } from '../../components/local-agent/LocalAgentPanel';
import { constrainPreviewPosition, previewPlacement, previewRailElements } from '../../services/computerPreview';

import { previewStack } from './previewStack';

/** The existing rail/Reader/composer geometry remains the authority for one card's position. */
export function useFloatingPreviewPosition(readerLayout:ConversationReaderLayout, index:number, count:number, aspect:number|undefined, concealed:boolean, overlay:RefObject<HTMLDivElement|null>, diagnostics:boolean) {
  const boundary=useRef<HTMLDivElement>(null), manual=useRef<PreviewPoint|null>(null), alignRef=useRef<(()=>void)|null>(null);
  useLayoutEffect(()=>{
    const el=boundary.current,layer=overlay.current,shell=layer?.parentElement;
    const pane=readerLayout.conversationBounds??shell?.querySelector<HTMLElement>('.achbit-gui-session-main');
    if(concealed||!el||!layer||!shell||!pane)return;
    const panel=pane.closest('.local-agent')??pane,composer=panel.querySelector<HTMLElement>('.local-agent__composer-shell');
    const rail=readerLayout.visible?null:shell.querySelector<HTMLElement>('.achbit-gui-context-panel');
    let content:Element[]=[];
    const align=()=>{
      const page=shell.getBoundingClientRect(),p=pane.getBoundingClientRect(),screen={width:innerWidth,height:innerHeight},r=rail?.getBoundingClientRect();
      const restore=panel.querySelector('.computer-preview-returns')?.getBoundingClientRect();
      const top=Math.max(p.top,restore?.bottom??0),bounds={left:p.left,right:p.right,top,bottom:p.bottom,width:p.width,height:p.bottom-top};
      const obstacles = composer?.querySelectorAll('.conversation-change-dock:not(:empty), .conversation-change-list:not([hidden]), .composer-pet__view, [role="listbox"], [role="menu"]');
      const inputTop = Math.min(composer?.getBoundingClientRect().top ?? p.bottom, ...Array.from(obstacles ?? [], n=>n.getBoundingClientRect()).filter(b=>b.width&&b.height).map(b=>b.top));
      const tail=Math.max(r?.top??0,...content.map(c=>c.getBoundingClientRect().bottom));
      const railSpace=r&&r.width>0?previewPlacement(bounds,r,tail,screen,screen.height):null;
      const inRail=!!(r&&railSpace&&railSpace.width>=160&&railSpace.maxHeight>=112);
      const area=inRail?railSpace!:previewPlacement(bounds,null,0,screen,inputTop);
      const parent=inRail?r!:bounds, left=Math.max(0,parent.left)+12, right=Math.min(screen.width,parent.right)-12;
      const home=previewStack({left,right,top:area.top,bottom:area.top+area.maxHeight,width:Math.max(0,right-left),height:area.maxHeight},index,count,aspect);
      const w=home.width;
      const want=manual.current??home;
      const onRail=r&&r.width&&(!manual.current?inRail:want.left+w>r.left&&railSpace&&railSpace.maxHeight>=88);
      const freeCrossing=!!manual.current&&onRail&&want.top>=tail+12&&want.left<r!.left;
      const safe=freeCrossing?{left:bounds.left,right:r!.right,top:Math.max(bounds.top,tail),bottom:Math.min(bounds.bottom,r!.bottom),width:r!.right-bounds.left,height:bounds.height}
        :onRail?{left:r!.left,top:tail,right:r!.right,bottom:r!.bottom,width:r!.width,height:r!.bottom-tail}:bounds;
      const bottom=onRail&&!freeCrossing?screen.height:inputTop;
      // Keep the picture's anchor and hit area. Only its disclosure may extend sideways.
      const picture=constrainPreviewPosition(want,{width:w,height:0},safe,screen,bottom);
      const limit=diagnostics ? constrainPreviewPosition(want,{width:Math.max(240,w),height:0},safe,screen,bottom) : picture;
      el.style.setProperty('--preview-picture-width',`${picture.width}px`);
      el.style.setProperty('--preview-picture-offset',`${picture.left-limit.left}px`);
      Object.assign(el.style,{width:`${limit.width}px`,maxHeight:`${limit.maxHeight}px`,visibility:limit.maxHeight<24?'hidden':''});
      const fit=constrainPreviewPosition(want,{width:limit.width,height:el.offsetHeight},safe,screen,bottom);
      el.style.left=`${fit.left-page.left}px`;el.style.top=`${fit.top-page.top}px`;
    };
    const observer=new ResizeObserver(align);for(const n of [shell,pane,composer,rail,el,panel.querySelector('.local-agent__viewport')])if(n)observer.observe(n);
    const refresh=()=>{const next=rail?previewRailElements(rail):[];for(const n of content)if(!next.includes(n))observer.unobserve(n);for(const n of next)if(!content.includes(n))observer.observe(n);content=next;align();};
    refresh();alignRef.current=align;const mutation=new MutationObserver(refresh);
    if(rail)mutation.observe(rail,{subtree:true,childList:true,attributes:true,attributeFilter:['class','style','hidden']});
    if(composer)mutation.observe(composer,{subtree:true,childList:true,attributes:true,attributeFilter:['class','hidden','aria-expanded']});
    const dock=composer?.querySelector('.conversation-change-dock');if(dock)mutation.observe(dock,{subtree:true,childList:true,attributes:true,attributeFilter:['style','hidden','aria-expanded']});
    const viewport=panel.querySelector('.local-agent__viewport');if(viewport)mutation.observe(viewport,{childList:true});
    rail?.addEventListener('scroll',align);window.addEventListener('resize',align);
    return()=>{alignRef.current=null;observer.disconnect();mutation.disconnect();rail?.removeEventListener('scroll',align);window.removeEventListener('resize',align);};
  },[readerLayout.visible,readerLayout.expanded,readerLayout.conversationBounds,index,count,aspect,concealed,overlay,diagnostics]);
  return { boundary, getPosition:()=>{
      const card=boundary.current;
      const anchor=diagnostics ? card?.querySelector('.computer-target-preview__media') : card;
      return anchor?.getBoundingClientRect()??null;
    },
    onMove:(p:PreviewPoint)=>{manual.current=p;alignRef.current?.();} };
}
