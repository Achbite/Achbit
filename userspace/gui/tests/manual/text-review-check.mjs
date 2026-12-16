// T-082. Same workbench and selection boundary as the desktop app.
import assert from 'node:assert/strict';

export async function checkTextReview({navigate, evaluate, until, click, cmd, key, frame, record}) {
  await navigate('reader-workbench', {paneMotion:'1',language:'zh-CN'});
  await until('window.readerWorkbench && document.querySelector(".local-agent")');
  await evaluate("readerWorkbench.openDocument('notes/review.md')");
  const source = '.reader-pane:not([hidden]) [data-review-path] li';
  const menu = '.selection-review-menu', editor = '.selection-review-editor';
  await until(`document.querySelector('${source} code')`);
  const select = async (second = false) => {
    const {start, end} = await evaluate(`(() => {
      const lines = document.querySelectorAll('${source}');
      const a = lines[${second ? 1 : 0}].getBoundingClientRect();
      const range = document.createRange(); range.selectNodeContents(lines[1]);
      const b = [...range.getClientRects()].at(-1);
      return {start:{x:a.left+1,y:a.top+10},end:{x:b.right-1,y:b.bottom-6}};
    })()`);
    const send = (type, point, button, buttons) => cmd('Input.dispatchMouseEvent', {type,...point, button,buttons,clickCount:1});
    await send('mousePressed',start,'left',1);
    await send('mouseMoved',end,'left',1);
    await send('mouseReleased',end,'left',0); await frame();
    const selected = await evaluate('String(getSelection())');
    assert.ok(selected.includes('听感') && selected.includes('vw') !== second, selected);
    const point = {x:start.x+15,y:start.y};
    await send('mousePressed',point,'right',2);
    await send('mouseReleased',point,'right',0);
    await until(`document.querySelector('${menu}')`);
    await frame();
  };
  const paint = () => evaluate(`(() => {
    const ranges = [...(CSS.highlights.get('achbit-review-passage') || [])];
    return {text:ranges.join(''), textOnly:ranges.every(r => r.startContainer===r.endContainer && r.startContainer.nodeType===3),
      native:String(getSelection()), reading:CSS.highlights.has('achbit-reading-selection'), count:ranges.length};
  })()`);
  const clear = async () => {
    await frame();
    assert.deepEqual(await paint(),{text:'',textOnly:true,native:'',reading:false,count:0});
  };
  await select();
  const initial = await paint();
  await record('selection-menu',initial,initial.text.includes('vw') && initial.text.includes('听感') && initial.textOnly);
  await click(menu+' button:first-child');
  await until(`document.activeElement === document.querySelector('${editor} textarea')`);
  const editing = await paint();
  await record('selection-editor',editing,editing.text.includes('vw') && editing.textOnly && editing.text===initial.text);
  await click(editor+' button[aria-label="取消"]'); await clear();
  await select(true);
  const next = await paint();
  assert.ok(next.text.includes('听感') && !next.text.includes('vw'));
  await key('Escape'); await clear();
  await select(); await click(menu+' button:last-child'); await clear();
  await select(); await click('.reader-pane:not([hidden]) [data-review-path] h2'); await clear();
  await select(); await click(menu+' button:first-child'); await key('Escape'); await clear();
  const draft = async comment => {
    await select(); await click(menu+' button:first-child');
    await until(`document.activeElement === document.querySelector('${editor} textarea')`);
    await cmd('Input.insertText',{text:comment});
    await frame();
  };
  // Dismissing an older draft must not dismiss an independent, newer selection.
  await draft('第一段');
  await evaluate(`(() => {
    const range=document.createRange();
    range.selectNodeContents(document.querySelectorAll('${source}')[1]);
    getSelection().removeAllRanges(); getSelection().addRange(range);
  })()`);
  await key('Escape');
  const independent = await paint();
  assert.equal(independent.count,0);
  assert.equal(independent.native,next.text);
  await evaluate('getSelection().removeAllRanges()'); await clear();

  // Reach the real attachment limit, without making any outbound request.
  const summary = '.local-agent__attachment-summary';
  for (let i=1; i<=8; i++) {
    await draft('批注 '+i);
    await click(editor+' button[type="submit"]');
    await clear();
    assert.equal(await evaluate(`document.querySelector('${summary}')?.textContent`),'标注 '+i);
  }
  await draft('第九条');
  await click(editor+' button[type="submit"]');
  const error = await evaluate(`document.querySelector('${editor} [role=alert]')?.textContent`);
  assert.match(error,/8 个附件/);
  assert.equal(await evaluate(`document.querySelector('${editor} textarea').value`),'第九条');
  await record('selection-failed-add',{error},(await paint()).text===initial.text);
  await click(editor+' button[aria-label="取消"]'); await clear();
  await click(summary);
  assert.deepEqual(await evaluate('[...document.querySelectorAll(".annotation-list li p")].map(p=>p.textContent)'),
    Array.from({length:8},(_,i)=>'批注 '+(i+1)));
  await key('Escape');
  await select(); await click(menu+' button:first-child');
  await evaluate(`document.querySelector('${source}').firstChild.textContent = '替换了原文'`);
  await clear();
  await key('Escape'); await clear();
  await record('selection-cancel-and-reselect',next,true);
}
