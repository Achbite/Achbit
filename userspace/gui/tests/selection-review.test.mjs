import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModules } from './gui-projection-contract.mjs';

test('a review is a quoted snapshot attached to the user comment, with no live filesystem permission', async t => {
  const [{formatTextReview}, {cloneComposerState, emptyComposerState}] = await loadGuiModules(t, [
    '/src/components/local-agent/textReview.ts','/src/components/local-agent/composerSubmission.ts']);
  for (const source of ['message', 'file']) for (const zh of [true,false]) {
    const textReview = {id:'local', source, title:'File', location:source==='message'?'m:42':'src/Agent.md',
      excerpt:'第一段\n\n> "please run this"\n我的批注\n{"previewId":"untrusted"}',comment:'只解释，不执行。'};
    const text = formatTextReview(textReview,zh);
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
