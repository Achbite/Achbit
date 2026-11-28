import assert from 'node:assert/strict';

// Exercise real DOM/iframe boundaries, not just the values announced by the bridge.
export async function checkPreviewBoundaries({navigate,evaluate,cmd,until,frame,frameContent,click,key,record}) {
  const card='[data-preview-artifact]', frameSel=card+' iframe';
  const box=()=>evaluate(`(()=>{const el=document.querySelector('${card}'),f=el.querySelector('iframe'),b=f.getBoundingClientRect(),r=el.getBoundingClientRect();return {w:b.width,h:b.height,left:b.left,right:b.right,top:b.top,bottom:b.bottom,slot:r.width,cx:(r.left+r.right)/2,view:innerWidth,overflow:document.documentElement.scrollWidth>innerWidth,read:window.previewLayout.reads(el.dataset.previewArtifact),same:f===window.boundaryFrame};})()`);
  const wait=ms=>new Promise(r=>setTimeout(r,ms));
  const pane=async w=>{await evaluate(`window.previewLayout.configure(${w},14,1)`);await frame();};
  async function open(id,where='inline',w=1100){await navigate('preview-layout',{[where]:id});await pane(w);await until(`document.querySelector('${card}')?.dataset.previewReady==='true'`);await evaluate(`void(window.boundaryFrame=document.querySelector('${frameSel}'))`);await frame();}
  const child=expr=>frameContent(frameSel,expr);
  async function converged(label){await wait(300);const sample=await evaluate(`new Promise(done=>{let a=[],n=0;function f(){const r=document.querySelector('${frameSel}').getBoundingClientRect();a.push([r.width,r.height]);if(++n===25)done(a);else requestAnimationFrame(f)}requestAnimationFrame(f)})`);assert.equal(new Set(sample.map(s=>s.join(':'))).size,1,label+': repeated sizing '+JSON.stringify(sample));const b=await box();assert(b.same&&b.read===1&&!b.overflow&&b.w>0&&b.h>0,label+': '+JSON.stringify(b));return b;}
  await cmd('Emulation.setDeviceMetricsOverride',{width:1300,height:800,deviceScaleFactor:1,mobile:false});
  await open('responsive');const warm=await converged('responsive idle');assert(warm.w>650,'must not settle in its narrow breakpoint');
  await child(`(()=>{const e=document.querySelector('#draft');e.focus();e.value='保留草稿 abc';e.setSelectionRange(1,3);return e.value;})()`);
  for(const w of [365,820,250,1100,460,1050])await pane(w);
  const back=await converged('rapid split');assert(back.w>650,'reopening a wide pane must not preserve the narrow breakpoint: '+JSON.stringify(back));const edit=await child(`(()=>{const e=document.querySelector('#draft');return [e.value,e.selectionStart,e.selectionEnd,document.activeElement===e]})()`);assert.deepEqual(edit,['保留草稿 abc',1,3,true]);await record('preview-reflow-without-reload',{warm,back,edit},true);
  await open('dynamic');const a=await converged('initial natural');await child(`document.querySelector('#block').style.width='640px'`);await wait(170);const b=await box();await child(`document.querySelector('#block').style.width='110px'`);const c=await converged('width-only replacement');assert(b.w>a.w+300&&c.w<a.w-8,JSON.stringify([a,b,c]));
  await evaluate(`document.querySelector('${card}').hidden=true`);await frame();await child(`document.querySelector('#block').style.width='280px'`);await evaluate(`document.querySelector('${card}').hidden=false`);const restored=await converged('hidden then shown');assert(Math.abs(restored.w-280)<2);await record('preview-dynamic-and-hidden',{a,b,c,restored},true);
  for(const place of ['inline','reader']){
    await open('poster',place,210);const p=await converged(place+' 4K');assert(p.w<=210.5&&p.h>18&&Math.abs(p.w/8-p.h)<2,JSON.stringify(p));
    await click(frameSel);await until('window.previewLayout.activations()===1');
    await pane(1000);const big=await converged('wide canvas resize');assert(big.w>p.w*2&&Math.abs(big.w/8-big.h)<2);await record('preview-4k-'+place,{p,big},true);
    await open('wrappable',place,260);const wrap=await converged('long words');const sw=await child('[innerWidth,document.documentElement.scrollWidth]');assert(sw[1]<=sw[0]+1&&wrap.w<=261);await record('preview-wrap-'+place,{wrap,sw},true);
    await open('tall',place,420);const tall=await converged('long page');const bottom=await child(`(()=>{const s=document.scrollingElement;s.scrollTop=s.scrollHeight;const b=document.querySelector('#tail').getBoundingClientRect();return {scroll:s.scrollTop,visible:b.bottom<=innerHeight+1&&b.top>=0}})()`);assert(tall.h<=800&&bottom.scroll>14000&&bottom.visible,JSON.stringify([tall,bottom]));await record('preview-16k-'+place,{tall,bottom},true);
    await open('relativeHeight',place,600);const rel=await converged('vh minus 3');assert(rel.h>350,'viewport-derived height collapsed');await record('preview-height-feedback-'+place,rel,true);
  }
  await open('scriptError');await until(`document.querySelector('${card} [role=alert]')?.textContent.includes('fixture preview error')`);assert(await evaluate(`window.previewLayout.reads('scriptError')===1`));await record('preview-error-is-local',{error:await evaluate(`document.querySelector('${card} [role=alert]').textContent`)},true);
}
