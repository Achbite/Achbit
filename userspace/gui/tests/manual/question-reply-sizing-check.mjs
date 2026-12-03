// Both routes mount production answer forms. Observe the live editor during a synchronous
// layout read as well as after editing: equal endpoints can hide a shrink/restore cycle.
function watchEditor(selector) {
  const editor = document.querySelector(selector);
  const nativeHeight = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight').get;
  let samples;
  Object.defineProperty(editor, 'scrollHeight', { configurable: true, get() {
    const height = nativeHeight.call(this); // Preserve the browser's actual layout/return value.
    samples?.push(this.clientHeight);
    return height;
  } });
  const snapshot = () => ({ width: editor.clientWidth, height: editor.clientHeight, inner: editor.scrollTop,
    content: nativeHeight.call(editor), cap: Number.parseFloat(getComputedStyle(editor).maxHeight),
    focused: editor === document.activeElement, caret: editor.selectionEnd, length: editor.value.length });
  window.replySizing = { editor, snapshot, begin: () => { samples = [editor.clientHeight]; },
    end: () => { const sizes = [...samples, editor.clientHeight]; samples = undefined; return Math.max(...sizes) - Math.min(...sizes); } };
}

export async function checkQuestionReplySizing({ navigate, evaluate, cmd, frame, click, record }) {
  const viewport = width => cmd('Emulation.setDeviceMetricsOverride', { width, height: 900, deviceScaleFactor: 1, mobile: false });
  const insert = text => cmd('Input.insertText', { text });
  const replace = async text => { await evaluate('replySizing.editor.select()'); await insert(text); await frame(); };
  const state = () => evaluate('replySizing.snapshot()');
  try {
    for (const [route, action] of [['history', 'conversation.question.input'], ['forwarded', 'composer.forwarded-answer.input']]) {
      await viewport(1200); await navigate('composer', { replySizing: '1' });
      const selector = `textarea[data-ui-action="${action}"]`;
      await evaluate('document.fonts.ready.then(() => true)'); await click(selector);
      await evaluate(`(${watchEditor.toString()})(${JSON.stringify(selector)})`);
      const short = await state(); await replace('first\nsecond\nthird'); const mid = await state();
      async function stableEdit(text, selectAll = false) {
        const before = await state(), previous = await evaluate('replySizing.editor.value');
        if (selectAll) await evaluate('replySizing.editor.select()');
        await evaluate('replySizing.begin()'); await insert(text); await frame();
        const change = await evaluate('replySizing.end()'), after = await state();
        const value = await evaluate('replySizing.editor.value');
        return { change, after, steady: change <= 1 && after.height === before.height && after.focused && after.caret === after.length
          && value === (selectAll ? text : previous + text) };
      }
      const middle = await stableEdit('x');
      const lines = Array.from({ length: 25 }, (_, i) => `row ${i}`).join('\n');
      await replace(lines); await evaluate('replySizing.editor.scrollTop = replySizing.editor.scrollHeight'); await frame();
      const cap = await state(), capped = await stableEdit('x'), replaced = await stableEdit(lines.replaceAll('row', 'new'), true);
      // A width change alone must remeasure the same draft and retain its selection/focus.
      const wraps = await evaluate(`(() => { const e=replySizing.editor, sample=document.createElement('canvas').getContext('2d');
        sample.font=getComputedStyle(e).font; return '界'.repeat(Math.ceil(e.clientWidth * 1.35 / sample.measureText('界').width)); })()`);
      await replace(wraps); await evaluate('replySizing.editor.setSelectionRange(2, 4, "backward")'); const wide = await state();
      await viewport(380); await frame(); await frame(); const narrow = await state();
      await viewport(1200); await frame(); await frame(); const restored = await state();
      const same = await evaluate('replySizing.editor === document.activeElement && replySizing.editor.selectionStart === 2 && replySizing.editor.selectionEnd === 4 && replySizing.editor.selectionDirection === "backward"');
      const retained = await evaluate('replySizing.editor.value'); await replace('short'); const shrunk = await state();
      // Compose and commit in the focused control, without submitting or replacing its DOM node.
      await evaluate('replySizing.editor.select()');
      await cmd('Input.imeSetComposition', { text: 'ni', selectionStart: 2, selectionEnd: 2 });
      await insert('你'); await frame();
      const composed = await evaluate('replySizing.editor === document.activeElement && replySizing.editor.value === "你" && replySizing.editor.selectionEnd === 1');
      const submissions = await evaluate('document.querySelector("output").value');
      await record('question-reply-sizing-' + route, { short, mid, middle, cap, capped, replaced, wide, narrow, restored, shrunk, same, composed, submissions },
        short.height < mid.height && mid.height < cap.height && cap.height === cap.cap && cap.inner > 0
        && middle.steady && capped.steady && replaced.steady && replaced.after.inner > 0 && Math.abs(capped.after.inner - cap.inner) <= 1
        && narrow.width < wide.width && narrow.height > wide.height && restored.height === wide.height && restored.width === wide.width
        && retained === wraps && same && shrunk.height === short.height && shrunk.inner === 0 && composed && submissions === '0');
    }
  } finally { await viewport(1200); }
}
