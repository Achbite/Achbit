// Real controls and viewport exposure; no seeding presentation receipts or invoking feature callbacks.
export async function checkUnappliedReminders({ navigate, evaluate, until, click, key, frame, record, cmd }) {
  const sel = id => `[data-ui-action="conversation.unapplied-inputs.${id}"]`;
  const text = () => evaluate('document.querySelector("#reminders").innerText');
  const button = id => `document.querySelector(${JSON.stringify(sel(id))})`;
  await navigate('status-reminders'); await cmd('Page.bringToFront'); await click('#reset');
  await until('document.hasFocus() && document.visibilityState === "visible"');
  await until('JSON.parse(localStorage.getItem("achbit:unapplied-seen:session:status-reminders-a") ?? "[]").includes("old")');
  let words = await text(); await record('one-inline-offer', { words }, words.includes('1 条消息未处理') && words.includes('恢复到草稿'));
  await navigate('status-reminders'); await until(button('history'));
  words = await text(); await record('passive-seen-quiet-on-reentry', { words }, words.includes('未发送消息记录（1）') && !words.includes('条消息未处理') && !words.includes('恢复到草稿'));
  await evaluate(`${button('history')}.focus()`); await key('Enter'); await until(`${button('history')}.getAttribute('aria-expanded')==='true'`);
  const actions = await evaluate(`[...document.querySelectorAll('#reminders [data-ui-action]')].map(el => el.dataset.uiAction.split('.').at(-1))`);
  await record('single-unapplied-history', { actions }, actions.includes('restore-all') && actions.includes('copy') && !actions.includes('restore'));
  await click(sel('restore-all')); const draft = await evaluate('document.querySelector(".fixture-draft").value');
  await record('history-keyboard-and-restore', { draft }, draft === '保留的未处理消息 old\nOriginal unsent text');
  await click('#reset'); await click(sel('dismiss')); await navigate('status-reminders');
  await until('document.querySelector(".fixture-draft") && !document.querySelector(".local-agent__unapplied-inputs")');
  await click('#new-unapplied'); await until(button('dismiss')); await click(sel('toggle')); await frame();
  words = await text(); await record('closed-stays-closed-and-new-stays-actionable', { words }, words.includes('1 条消息未处理') && words.includes('保留的未处理消息 new:1') && !words.includes('保留的未处理消息 old'));
}
