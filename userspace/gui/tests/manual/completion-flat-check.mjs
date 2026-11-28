import assert from 'node:assert/strict';

// Inspect shipped pixels, not CSS selectors as a proxy for the missing frame.
export async function checkFlatCompletion({ navigateEntry, evaluate, cmd, key, until, record }) {
  const move = (type, x, y) => cmd('Input.dispatchMouseEvent', { type, x, y,
    ...(type === 'mouseMoved' ? {} : { button: 'left', buttons: type === 'mousePressed' ? 1 : 0, clickCount: 1 }) });
  const clickAt = async (x, y) => { await move('mouseMoved', x, y); await move('mousePressed', x, y); await move('mouseReleased', x, y); };
  const stable = () => evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');
  const hits = () => evaluate(`(()=>{const w=innerWidth,h=innerHeight,p=[[1,1],[w-2,1],[1,h-2],[w-2,h-2],[2,h/2],[w-3,h/2],[8,58],[w/2,7],[w/2,h-10]];return p.map(([x,y])=>[x,y,document.elementFromPoint(x,y)?.closest('button')?.id??null])})()`);
  const paint = async points => {
    const png = await cmd('Page.captureScreenshot', { format:'png',captureBeyondViewport:false });
    return evaluate(`(async()=>{const image=new Image();image.src='data:image/png;base64,${png.data}';await image.decode();const c=document.createElement('canvas');c.width=image.width;c.height=image.height;const x=c.getContext('2d',{willReadFrequently:true});x.drawImage(image,0,0);return ${JSON.stringify(points)}.map(([a,b])=>[...x.getImageData(a,b,1,1).data].join(','))})()`);
  };
  const {identifier} = await cmd('Page.addScriptToEvaluateOnNewDocument', {source:`window.flatCalls=[];window.__TAURI__={core:{invoke:async(command,args)=>window.flatCalls.push([command,args?.sessionId??null])}}`});
  const notice = { body:'两个任务使用同一标题', title:'任务已完成', open:'查看会话', dismiss:'关闭提醒' };
  try {
    await cmd('Emulation.setDeviceMetricsOverride',{width:360,height:116,deviceScaleFactor:1,mobile:false});
    await cmd('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
    for (const [theme,id] of [['light','session:flat-A'],['dark','session:flat-B']]) {
      const appearance=JSON.stringify({dark:theme==='dark',language:'zh-CN',scale:1});
      await navigateEntry('/built-reminder/completion.html',{...notice,session:id,appearance});
      await until(`document.querySelector('#id')?.title===${JSON.stringify(id)}`);
      await evaluate('document.fonts.ready.then(()=>true)');
      const points=await hits();assert.ok(points.every(p=>p[2]==='open'), 'the open action must reach the window edges: '+JSON.stringify(points));
      // Dismiss is a sibling, so hovering it does not highlight Open; the corners must remain the same paper.
      const close=await evaluate(`(()=>{const e=document.querySelector('#dismiss'),r=e.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()`);
      await move('mouseMoved',...close);await stable();
      await until('document.querySelector("#open").getAnimations().length===0');
      const rest=await paint(points);assert.equal(new Set(rest).size,1,'no second outline or rim at rest');
      await move('mouseMoved',2,58);await stable();await until('document.querySelector("#open").getAnimations().length===0');
      const hover=await paint(points);assert.equal(new Set(hover).size,1,'all four sides receive the same hover fill');assert.notEqual(hover[0],rest[0]);
      await move('mousePressed',2,58);await stable();await until('document.querySelector("#open").getAnimations().length===0');
      const press=await paint(points);assert.equal(new Set(press).size,1);assert.notEqual(press[0],hover[0]);
      await move('mouseReleased',2,58);await clickAt(...close);
      assert.deepEqual(await evaluate('window.flatCalls'),[['achbit_open_completion',id],['achbit_dismiss_completion',null]]);
      await record('completion-single-surface-'+theme,{session:id,points,rest:rest[0],hover:hover[0],pressed:press[0]},true);
    }
    // An incomplete notice may still be dismissed, but no click or Enter can select a made-up Session.
    await navigateEntry('/built-reminder/completion.html',notice);await until('document.querySelector("#open")?.disabled');
    await clickAt(2,58);await clickAt(75,55);await key('Tab');
    assert.equal(await evaluate('document.activeElement?.id'),'dismiss');await key('Enter');
    assert.deepEqual(await evaluate('window.flatCalls'),[['achbit_dismiss_completion',null]]);
  } finally {await cmd('Page.removeScriptToEvaluateOnNewDocument',{identifier});await cmd('Emulation.setEmulatedMedia',{features:[]});}
}
