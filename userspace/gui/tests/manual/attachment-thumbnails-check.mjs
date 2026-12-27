import assert from 'node:assert/strict';

// Measure the production controls, not just the <img>: an oversized button is a letterbox too.
export async function checkAttachmentThumbnails({ navigate, evaluate, cmd, until, frame, click, key, record }) {
  await navigate('messages', { thumbnails: '1' });
  const sent = '.local-agent__message-attachments .local-agent__message-image';
  const draft = '.local-agent__image-attachment > .conversation-image-review__open';
  const rail = '.local-agent__draft-attachments';
  const editor = '[data-ui-action="composer.controls.input"]';
  await until(`document.querySelectorAll('${sent} > img').length === 4 && [...document.querySelectorAll('${sent} > img')].every(i => i.complete && i.naturalWidth)`);
  // Paste local PNGs via the actual composer handler. Avoid the system clipboard and any real Session.
  await evaluate(`(async () => {
    const data = new DataTransfer();
    for (const i of document.querySelectorAll('${sent} > img')) {
      const c = document.createElement('canvas'); c.width = i.naturalWidth; c.height = i.naturalHeight;
      c.getContext('2d').drawImage(i, 0, 0);
      data.items.add(new File([await new Promise(done => c.toBlob(done, 'image/png'))], i.alt.replace('.svg', '.png'), {type: 'image/png'}));
    }
    const editor = document.querySelector('${editor}'); editor.focus();
    editor.dispatchEvent(new ClipboardEvent('paste', {clipboardData: data, bubbles: true, cancelable: true}));
  })()`);
  await until(`document.querySelectorAll('${draft} > img').length === 4 && [...document.querySelectorAll('${draft} > img')].every(i => i.complete && i.naturalWidth)`);
  for (const width of [1080, 320]) {
    await cmd('Emulation.setDeviceMetricsOverride', { width, height: 850, deviceScaleFactor: 1, mobile: false });
    await evaluate(`document.documentElement.dataset.theme = '${width === 320 ? 'dark' : 'light'}'`); await frame();
    const geometry = await evaluate(`(() => {
      const inspect = (selector) => [...document.querySelectorAll(selector)].map(b => {
        const i = b.querySelector('img'), s = getComputedStyle(b), box = b.getBoundingClientRect(), r = i.getBoundingClientRect();
        return { natural: [i.naturalWidth, i.naturalHeight], image: [r.width, r.height], button: [box.width, box.height],
          noFrame: s.borderTopWidth === '0px' && s.padding === '0px' && s.backgroundColor === 'rgba(0, 0, 0, 0)' };
      });
      const rail = document.querySelector('${rail}');
      const tiles = [...rail.querySelectorAll('.local-agent__image-attachment')];
      const track = document.querySelector('${sent}').closest('.local-agent__attachment-scroll');
      const slots = [...track.querySelectorAll('.local-agent__message-image-slot')];
      return { sent: inspect('${sent}'), draft: inspect('${draft}'),
        oneRow: slots.length === 4 && new Set(slots.map(s => s.offsetTop)).size === 1, sentScrolls: track.scrollWidth > track.clientWidth,
        compactTiles: tiles.every(el => Math.abs(el.getBoundingClientRect().width - Math.max(48, el.firstElementChild.getBoundingClientRect().width)) < 1),
        pageFits: document.documentElement.scrollWidth <= innerWidth, draftScrolls: rail.scrollWidth > rail.clientWidth,
        tileIsClear: tiles.every(e => {const s=getComputedStyle(e);return s.borderWidth === '0px' && s.backgroundColor === 'rgba(0, 0, 0, 0)';}) };
    })()`);
    for (const [items, maxWidth, maxHeight] of [[geometry.sent, 176, 64], [geometry.draft, 176, 96]]) {
      for (const { natural: [nw, nh], image: [w, h], button: [bw, bh], noFrame } of items) {
        assert.ok(w > 0 && h > 0 && w <= Math.min(nw, maxWidth) + 1 && h <= Math.min(nh, maxHeight) + 1 && Math.abs(h - w * nh / nw) < 1, 'full image fits without distortion: ' + JSON.stringify(geometry));
        assert.ok(noFrame && Math.abs(bw - Math.max(24, w)) < 1 && Math.abs(bh - Math.max(24, h)) < 1, 'the button hugs the image, apart from the minimum hit target: ' + JSON.stringify(geometry));
      }
    }
    assert.ok(Math.abs(geometry.sent[0].image[0] - 64 * 1440 / 810) < 1 && geometry.draft[0].image[0] > 80 && geometry.tileIsClear && geometry.compactTiles && geometry.pageFits, JSON.stringify(geometry));
    assert.ok(geometry.oneRow, JSON.stringify(geometry));
    assert.equal(geometry.sentScrolls, width === 320);
    if (geometry.sentScrolls) {
      await evaluate(`document.querySelector('${sent}').focus()`);
      await key('End');
      assert.equal(await evaluate('document.activeElement.querySelector("img")?.naturalWidth'), 16);
      await key('ArrowLeft');
      assert.equal(await evaluate('document.activeElement.querySelector("img")?.naturalWidth'), 1800);
      await key('Home');
      assert.equal(await evaluate('document.activeElement.querySelector("img")?.naturalWidth'), 1440);
      await click('.local-agent__rail-next');
      await until(`document.querySelector('${sent}').closest('.local-agent__attachment-scroll').scrollLeft > 0`);
      await click('.local-agent__rail-back');
      await until(`document.querySelector('${sent}').closest('.local-agent__attachment-scroll').scrollLeft === 0`);
    }
    assert.equal(geometry.draftScrolls, width === 320, 'scroll only when the thumbnails do not fit');
    await record('attachment-thumbnails-' + width, geometry, true);
  }
  // A split pane can be narrower than the transcript's usual thumbnail limit.
  await evaluate(`document.querySelector('.fixture-main').style.width = '220px'`); await frame();
  const fitsPane = await evaluate(`(() => {
    const b = document.querySelector('${sent}'), group = b.closest('.local-agent__attachment-scroll').getBoundingClientRect(), r = b.querySelector('img').getBoundingClientRect();
    return r.width <= 176 && r.left >= group.left - 1 && r.right <= group.right + 1 && Math.abs(r.height - r.width * 810 / 1440) < 1;
  })()`);
  assert.ok(fitsPane, 'a sent image also scales down to the available column width');
  await evaluate(`document.querySelector('.fixture-main').style.removeProperty('width')`); await frame();
  // Reflow can move transcript rows as the viewport follows the latest message. Activate the named image by keyboard.
  await evaluate(`document.querySelector('${sent}').focus()`); await key('Enter');
  await until('document.querySelector(".conversation-image-review__dialog[open][data-lightbox] img")?.naturalWidth === 1440');
  assert.equal(await evaluate('window.openedMessageAttachment'), undefined, 'viewing an image stays in place');
  await key('Escape'); await until('!document.querySelector(".conversation-image-review__dialog[open]")');
  const remove = '.local-agent__image-attachment-remove';
  await click(editor);
  await cmd('Input.insertText', {text:'draft'});
  await evaluate(`document.querySelector('${editor}').setSelectionRange(1,4,'backward')`);
  await click(draft); await until('document.querySelector(".conversation-image-review__dialog[open]")');
  await key('Escape'); await until('!document.querySelector(".conversation-image-review__dialog[open]")');
  assert.deepEqual(await evaluate(`(() => {const e=document.querySelector('${editor}');
    return [document.activeElement===e,e.selectionStart,e.selectionEnd,e.selectionDirection]})()`), [true,1,4,'backward']);
  await cmd('Input.insertText', {text:'one'});
  assert.equal(await evaluate(`document.querySelector('${editor}').value`),'donet');
  await key('Tab'); await evaluate(`document.querySelector('${draft}').focus()`); await key('Enter');
  await until('document.querySelector(".conversation-image-review__dialog[open]")');
  await key('Escape'); await until(`document.activeElement===document.querySelector('${draft}')`);
  // Only this draft image is removed; the sent resource references and all other images survive.
  await evaluate(`document.querySelector('${draft}').focus()`); await key('Tab');
  assert.ok(await evaluate(`document.activeElement.matches('${remove}') && getComputedStyle(document.activeElement).opacity === '1'`));
  await key('Enter'); await until(`document.querySelectorAll('${draft}').length === 3`);
  assert.equal(await evaluate(`document.querySelectorAll('${sent}').length`), 4);
  await cmd('Emulation.setDeviceMetricsOverride', { width: 1200, height: 900, deviceScaleFactor: 1, mobile: false });

  // The @ suggestion layer includes the draft itself. Its outside press must not
  // blur the return target before the attachment receives its mousedown.
  await navigate('reader-workbench', { attachmentCards: 'recovered', changeOverlay: 'wide' });
  await until(`document.querySelector('${draft} img')?.naturalWidth>0`);
  const picker = '.local-agent__plugin-picker';
  await click(editor);
  await evaluate(`window.mentionDraft=document.querySelector('${editor}'); void 0`);
  for (const action of ['open', 'remove']) {
    await evaluate('mentionDraft.setSelectionRange(mentionDraft.value.length,mentionDraft.value.length)');
    await cmd('Input.insertText', { text: ' @' });
    await until(`document.querySelector('${picker}')?.getClientRects().length`);
    const before = await evaluate(`(()=>{mentionDraft.setSelectionRange(2,8,'backward');return mentionDraft.value})()`);
    if (action === 'open') {
      await click(draft);
      await until(`document.querySelector('dialog.conversation-image-review__dialog[open]')?.contains(document.activeElement)`);
      await key('Escape'); await until(`!document.querySelector('dialog.conversation-image-review__dialog[open]')`);
    } else {
      const n = await evaluate(`document.querySelectorAll('${draft}').length`);
      const point = await evaluate(`(()=>{const r=document.querySelector('${draft}').getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
      await cmd('Input.dispatchMouseEvent', {type:'mouseMoved', ...point});
      await until(`getComputedStyle(document.querySelector('${remove}')).pointerEvents==='auto'`);
      await click(remove); await until(`document.querySelectorAll('${draft}').length===${n-1}`);
    }
    const restored = await evaluate(`({focused:document.activeElement===mentionDraft, picker:!!document.querySelector('${picker}'),
      selection:[mentionDraft.selectionStart,mentionDraft.selectionEnd,mentionDraft.selectionDirection]})`);
    await cmd('Input.insertText', { text:'继续' });
    const replaced = await evaluate('mentionDraft.value') === before.slice(0,2)+'继续'+before.slice(8);
    await record('mention-image-'+action, {restored,replaced}, restored.focused && !restored.picker
      && restored.selection.join() === '2,8,backward' && replaced);
  }
}
