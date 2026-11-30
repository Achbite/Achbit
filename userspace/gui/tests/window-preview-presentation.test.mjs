import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('pixels and a failed window operation are separate, and full diagnostics live in a closed disclosure', async t => {
  const [{presentWindow},{FloatingComputerPreview}]=await loadGuiModules(t,['/src/achbit-gui/layout/windowPreviewPresentation.ts','/src/achbit-gui/layout/FloatingComputerPreview.tsx']);
  const ax='Could not read AXWindows (AX error -25211)', target={windowId:8,pid:9,generation:2,app:'Achbit',title:'Achbit',width:500,height:300};
  const frame={sequence:4,capturedAt:'0',width:500,height:300,dataUrl:'data:image/png;base64,AA=='};
  const view={state:'active',target,frame,reason:ax};
  for(const language of ['zh-CN','en-US']){
    const healthy=presentWindow({...view,reason:''},language), partial=presentWindow(view,language), open=presentWindow(view,language,`Error: ${ax}`);
    assert.notEqual(healthy.state,partial.state);assert.equal(partial.issues[0].lane,'source');assert.equal(partial.issues[0].detail,ax);
    assert.deepEqual(open.issues.map(i=>i.lane),['open','source']);assert.equal(open.issues[0].detail,`Error: ${ax}`);
    assert.doesNotMatch(open.issues.map(i=>i.label).join(' '),/permission|设置|授权/i);
    const props={language,sessionId:'s',runId:'r',view,readerLayout:{visible:false,expanded:false,conversationBounds:null},index:0,concealed:false,raised:false,
      overlay:{current:null},onShowTarget:()=>assert.fail('render must not activate'),onRaise(){},onDismiss(){}};
    const html=renderToStaticMarkup(createElement(FloatingComputerPreview,props));
    assert.match(html,/<img\b/); assert.doesNotMatch(html,/<details[^>]*\sopen\b|窗口 1|window 1/i);
    const [before,after]=html.split('<details');assert.doesNotMatch(before,/AXWindows/);assert.match(after,/<pre>Could not read AXWindows \(AX error -25211\)<\/pre>/);
    assert.doesNotMatch(renderToStaticMarkup(createElement(FloatingComputerPreview,{...props,view:{...view,reason:undefined}})),/<details/);
    assert.doesNotMatch(renderToStaticMarkup(createElement(FloatingComputerPreview,{...props,view:{state:'accessibility',target}})),/<img/);
    const multiple=presentWindow({state:'failed',target,frameError:'capture error',reason:'source error'},language,'activation error');
    assert.deepEqual(multiple.issues.map(i=>i.detail),['activation error','capture error','source error']);
  }
});
