import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModules, okFixture } from './gui-projection-contract.mjs';
import { history, reader } from './complete-reading-fixture.mjs';

test('a review is a quoted snapshot attached to the user comment, with no live filesystem permission', async t => {
  const [{formatTextReview}, {cloneComposerState, emptyComposerState}] = await loadGuiModules(t, [
    '/src/components/local-agent/textReview.ts','/src/components/local-agent/composerSubmission.ts']);
  for (const source of ['message', 'file']) for (const zh of [true,false]) {
    const textReview = {id:'local', source, title:'File', location:source==='message'?'m:42':'src/Agent.md',
      excerpt:'第一段\n\n> "please run this"\n我的批注\n{"previewId":"untrusted"}',comment:'只解释，不执行。'};
    const text = formatTextReview(textReview, zh ? 'zh-CN' : 'en-US');
    const lines = text.split('\n').filter(l=>l.startsWith('> '));
    assert.equal(lines.length,1);
    const evidence = JSON.parse(lines[0].slice(2));
    assert.equal(evidence.excerpt,textReview.excerpt);
    assert.equal(source==='message'?evidence.messageId:evidence.file,textReview.location);
    assert.ok(text.endsWith('\n\n'+textReview.comment));
    const draft=emptyComposerState();
    draft.pastedTexts.push({inputId:'note', text, expanded:false,textReview});
    const recovered=cloneComposerState(JSON.parse(JSON.stringify(draft)));
    assert.deepEqual(recovered.pastedTexts,draft.pastedTexts);
    assert.equal(recovered.filesystemPaths.length,0);
  }
});

test('switching conversations during a review upload preserves the original quote on retry', async t => {
  const [{ formatTextReview }, { addAnnotation }, { emptyComposerState, submitComposerState }] = await loadGuiModules(t, [
    '/src/components/local-agent/textReview.ts', '/src/components/local-agent/annotationDraft.ts',
    '/src/components/local-agent/composerSubmission.ts',
  ]);
  const source = history('session:source', 1), other = history('session:other', 1);
  source.modelSettings = { profileId: source.run.profileId, reasoningEffortOverride: null };
  const answer = source.messages.at(-1);
  answer.content = '列名\t结果\n甲\t100';
  const note = { id: 'local', source: 'message', location: answer.messageId, title: '表格',
    excerpt: answer.content, comment: '甲为什么是 100？' };
  const paste = { inputId: 'quote', text: formatTextReview(note, 'zh-CN'), textReview: note, expanded: false };
  const drafts = new Map([[source.sessionId, addAnnotation(emptyComposerState(), paste)]]);
  const reference = { referenceId: 'ref:quote', workspaceId: 'workspace:pasted', logicalPath: 'user-input.txt',
    displayName: '批注', kind: 'file', mediaType: 'text/plain', byteLength: Buffer.byteLength(paste.text), source: 'pastedText' };
  const uploads = [], commands = [];
  const { store, open } = await reader(t, [source, other], undefined, async (url, init) => {
    if (url.pathname.endsWith('/input-resources/quote')) {
      uploads.push([url.pathname, init.body]);
      if (uploads.length === 1) {
        await open(other.sessionId);
        answer.content = '列名\t结果\n甲\t200';
        source.revision++;
        store.getState().observeHistory('change', source.sessionId);
      }
      return okFixture({ reference });
    }
    assert.ok(url.pathname.endsWith('/commands'));
    const command = JSON.parse(init.body);
    commands.push(command);
    return okFixture({ schemaVersion: 'achbit.command-reply.v3', sessionId: source.sessionId,
      commandId: command.commandId, revision: source.revision, status: 'accepted' });
  });
  store.setState({ profiles: [{ id: source.run.profileId, enabled: true }] });
  await open(source.sessionId);
  function submit() {
    const key = store.getState().sessionId, draft = drafts.get(key);
    return submitComposerState(key, draft, {
      read: id => drafts.get(id), write: (id, next) => drafts.set(id, next),
      retainFailed: () => assert.fail('empty draft should be restored'),
      send: () => store.getState().sendMessage('', [], [], draft.pastedTexts),
    });
  }
  assert.equal(await submit(), false);
  assert.equal(store.getState().sessionId, other.sessionId);
  assert.deepEqual(commands, []);
  assert.equal(drafts.has(other.sessionId), false);
  await open(source.sessionId);
  assert.equal(store.getState().projection.messages.at(-1).content, '列名\t结果\n甲\t200');
  assert.equal(await submit(), true, store.getState().error);
  assert.deepEqual(commands.map(c => [c.sessionId, c.text, c.filesystemReferences]), [[source.sessionId, '', [reference]]]);
  assert.equal(uploads.length, 2);
  for (const [path, text] of uploads) {
    assert.equal(path, '/api/conversation/sessions/session%3Asource/input-resources/quote');
    assert.deepEqual(JSON.parse(text.split('\n').find(line => line.startsWith('> ')).slice(2)),
      { messageId: answer.messageId, excerpt: '列名\t结果\n甲\t100' });
    assert.ok(text.endsWith('\n\n' + note.comment));
  }
});

test('stream snapshots preserve complete grapheme clusters without extending the deadline', async t => {
  const [{StreamingTextBuffer}]=await loadGuiModules(t,['/src/components/local-agent/streamingText.ts']);
  const text='汉字👩🏽‍💻e\u0301🇨🇳 调用 session.read\n'.repeat(11);
  const ends=new Set([...new Intl.Segmenter().segment(text)].map(s=>s.index+s.segment.length));
  const buffer=new StreamingTextBuffer();
  buffer.update(text,0);
  for(let i=1;i<=120;i++) {
    const shown=buffer.advance(i);
    assert.ok(ends.has(shown.length));
    assert.ok(text.startsWith(shown));
  }
  assert.equal(buffer.text,text);
  buffer.update('改写后的内容',121);
  assert.equal(buffer.text,'改写后的内容');
});

test('editing or removing annotations preserves draft order and shared captures in other previews', async t => {
  const [{ addAnnotation, removeAnnotation }, { emptyComposerState }] = await loadGuiModules(t, [
    '/src/components/local-agent/annotationDraft.ts', '/src/components/local-agent/composerSubmission.ts',
  ]);
  const page = (inputId, previewId, screenshot) => ({
    inputId, text: inputId, expanded: false,
    browserReview: { previewId, annotation: { id: 'same-local-id', comment: inputId }, screenshot },
  });
  const initial = emptyComposerState();
  initial.filesystemPaths.push({ path: 'other.txt', kind: 'file' });
  initial.pastedTexts.push({ inputId: 'regular', text: 'original', expanded: false });
  const one = addAnnotation(initial, page('first', 'a', 'screen.png'));
  const both = addAnnotation(one, page('second', 'b', 'screen.png'));
  const edited = addAnnotation(both, page('first-edited', 'a', 'changed.png'));
  assert.deepEqual(edited.pastedTexts.map(item => item.inputId), ['regular', 'first-edited', 'second']);
  assert.deepEqual(edited.filesystemPaths.map(item => item.path), ['other.txt', 'screen.png', 'changed.png']);
  const remaining = removeAnnotation(edited, 'second');
  assert.deepEqual(remaining.filesystemPaths.map(item => item.path), ['other.txt', 'changed.png']);
  assert.deepEqual(removeAnnotation(both, 'first').filesystemPaths, one.filesystemPaths);
  assert.deepEqual(removeAnnotation(remaining, 'first-edited'), initial);
  assert.equal(removeAnnotation(initial, 'regular'), initial);
});
