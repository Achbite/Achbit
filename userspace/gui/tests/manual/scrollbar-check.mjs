import assert from 'node:assert/strict';

// Exercise the shipped stylesheet and native scrollbar hit targets on two nested axes.
export async function checkScrollbars({ navigateEntry, cmd, evaluate, frame, until, record }, entry) {
  const windowName = entry.endsWith('/index.html') ? 'workbench' : 'reminder';
  await navigateEntry(entry);
  await evaluate(`(() => {
    const outer = document.createElement('div');
    outer.id = 'scroll-test-y';
    outer.style.cssText = 'position:fixed;z-index:2147483647;left:24px;top:32px;width:200px;height:150px;box-sizing:border-box;padding-right:24px;overflow:auto;background:Canvas;color:CanvasText';
    outer.innerHTML = '<div style="height:480px;padding:25px 12px;box-sizing:border-box"><div id="scroll-test-x" style="width:150px;height:65px;overflow:auto;background:Canvas"><div style="width:450px;height:5px"></div></div></div>';
    document.body.append(outer);
  })()`);
  const position = axis => evaluate(`(() => {
    const el = document.getElementById('scroll-test-${axis}');
    const r = el.getBoundingClientRect(), horizontal = '${axis}' === 'x';
    const size = horizontal ? el.clientWidth : el.clientHeight;
    const total = horizontal ? el.scrollWidth : el.scrollHeight;
    const offset = horizontal ? el.scrollLeft : el.scrollTop;
    const middle = (offset + size / 2) * size / total;
    return {
      x: Math.floor(horizontal ? r.left + middle : r.right - 3),
      y: Math.floor(horizontal ? r.bottom - 3 : r.top + middle),
      gutter: horizontal ? el.offsetHeight - el.clientHeight : el.offsetWidth - el.clientWidth,
      offset, active: el.hasAttribute('data-ac-scrolling')
    };
  })()`);
  async function pixel(x, y) {
    const { data } = await cmd('Page.captureScreenshot', {
      format: 'png', captureBeyondViewport: false,
    });
    return evaluate(`(async () => {
      const image = new Image(); image.src = 'data:image/png;base64,${data}'; await image.decode();
      const canvas = document.createElement('canvas'), ctx = canvas.getContext('2d');
      ctx.drawImage(image, -${x}, -${y});
      return Array.from(ctx.getImageData(0, 0, 1, 1).data).join(',');
    })()`);
  }
  const mouse = (type, x, y, buttons = 0) => cmd('Input.dispatchMouseEvent', {
    type, x, y, buttons, button: buttons || type === 'mouseReleased' ? 'left' : 'none',
    ...(type === 'mouseMoved' ? {} : { clickCount: 1 }),
  });
  const pause = ms => new Promise(done => setTimeout(done, ms));
  const idle = async axis => {
    await until(`!document.getElementById('scroll-test-${axis}').hasAttribute('data-ac-scrolling')`);
    await pause(150); // allow the optional paint transition to finish
  };
  const sample = async axis => { const p = await position(axis); return pixel(p.x, p.y); };

  try {
    for (const contrast of ['none', 'active']) {
      await cmd('Emulation.setEmulatedMedia', { features: [
        { name: 'forced-colors', value: contrast },
        { name: 'prefers-reduced-motion', value: contrast === 'active' ? 'reduce' : 'no-preference' },
      ] });
      for (const axis of ['x', 'y']) {
        await evaluate("document.getElementById('scroll-test-y').scrollTop = 0; document.getElementById('scroll-test-x').scrollLeft = 0");
        await mouse('mouseMoved', 50, 65);
        await frame(); // resetting either axis can enqueue its own scroll event
        await Promise.all([idle('x'), idle('y')]);
        const initial = await position(axis);
        assert.ok(initial.gutter > 0, 'exercise a classic scrollbar with reserved space');
        const bg = await sample(axis);
        assert.equal(bg, await pixel(150, 80), axis + ' idle thumb blends into its pane');
        const left = axis === 'x';
        await cmd('Input.dispatchMouseEvent', {type:'mouseWheel', x:50, y:left ? 65 : 158, deltaX:left ? 32 : 0, deltaY:left ? 0 : 32});
        await until(`document.getElementById('scroll-test-${axis}').hasAttribute('data-ac-scrolling')`);
        const moved = await position(axis);
        assert.ok(moved.offset > 0, axis + ' wheel moved the native viewport');
        assert.equal((await position(left ? 'y' : 'x')).active, false, 'nested viewports track activity independently');
        assert.equal(moved.gutter, initial.gutter, 'scroll activity preserves the cross-axis viewport size');
        const active = await sample(axis);
        assert.notEqual(active, bg, axis + ' thumb paints during scrolling');
        await pause(600);
        assert.ok((await position(axis)).active, axis + ' leaves time to acquire the thumb after a wheel event');
        await idle(axis);
        assert.equal(await sample(axis), bg, axis + ' hides while pointer stays over content');
        // Hovering a vertical rail must not summon a resting thumb; a horizontal rail
        // keeps its hover reveal so wide tables still announce sideways overflow.
        await mouse('mouseMoved', moved.x, moved.y);
        await pause(200);
        if (left) assert.notEqual(await sample(axis), bg, axis + ' horizontal hover reveals the rail');
        else assert.equal(await sample(axis), bg, axis + ' vertical hover alone leaves the resting thumb hidden');
        await mouse('mouseMoved', 50, 65);
        await frame();
        await idle(axis);
        // Scrolling reveals it, and a pointer resting on the revealed thumb holds it.
        await cmd('Input.dispatchMouseEvent', {type:'mouseWheel', x:50, y:left ? 65 : 158, deltaX:left ? 32 : 0, deltaY:left ? 0 : 32});
        await until(`document.getElementById('scroll-test-${axis}').hasAttribute('data-ac-scrolling')`);
        const revealed = await position(axis);
        await mouse('mouseMoved', revealed.x, revealed.y);
        await pause(1900);
        assert.notEqual(await sample(axis), bg, axis + ' hover holds the thumb that scrolling revealed');
        // The vertical viewport's right padding is content, immediately inside its 10px gutter.
        await mouse('mouseMoved', left ? 50 : revealed.x - revealed.gutter - 5, left ? 65 : revealed.y);
        await idle(axis);
        assert.equal(await sample(axis), bg, axis + ' leaving the rail fades the revealed thumb');
        await cmd('Input.dispatchMouseEvent', {type:'mouseWheel', x:50, y:left ? 65 : 158, deltaX:left ? 32 : 0, deltaY:left ? 0 : 32});
        await until(`document.getElementById('scroll-test-${axis}').hasAttribute('data-ac-scrolling')`);
        const grabbed = await position(axis);
        await mouse('mouseMoved', grabbed.x, grabbed.y);
        await mouse('mousePressed', grabbed.x, grabbed.y, 1);
        await frame();
        await mouse('mouseMoved', grabbed.x + (left ? 8 : 0), grabbed.y + (left ? 0 : 8), 1);
        await frame();
        const dragX = grabbed.x + (left ? 16 : -12), dragY = grabbed.y + (left ? -12 : 16);
        await mouse('mouseMoved', dragX, dragY, 1);
        await frame();
        // A native drag owns the thumb past the idle grace; there is no pointer move
        // to observe while the bar holds the capture, so the press itself keeps it.
        await pause(1700);
        const dragged = await position(axis);
        assert.ok(dragged.offset > grabbed.offset, axis + ' native drag moves the viewport');
        assert.notEqual(await sample(axis), bg, axis + ' thumb stays visible while pressed off the rail');
        await mouse('mouseReleased', dragX, dragY);
        await mouse('mouseMoved', 50, 65);
        await idle(axis);
        assert.equal(await sample(axis), bg, axis + ' released thumb hides');
        assert.equal((await position(axis)).gutter, initial.gutter, 'idle preserves the gutter');
        await record(windowName + '-scrollbar-' + axis + '-contrast-' + contrast,
          { bg, active, from: grabbed.offset, to: dragged.offset, gutter: initial.gutter }, true);
      }
    }
  } finally {
    await cmd('Emulation.setEmulatedMedia', {features:[]});
    await evaluate("document.getElementById('scroll-test-y')?.remove()");
  }
}
