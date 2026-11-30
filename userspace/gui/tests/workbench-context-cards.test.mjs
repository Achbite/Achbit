import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { loadGuiModule } from './gui-projection-contract.mjs';

const text = html => html.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();

test('task progress is an unnumbered read-only list; task content, sequence and unfinished states survive', async t => {
  const { ConversationTasks } = await loadGuiModule(t, '/src/achbit-gui/layout/AchbitTaskPanel.tsx');
  const items = [{ text: 'Check **API v2**', status: 'completed' }, { text: 'Read RFC 9110', status: 'inProgress' },
    { text: 'Await approval', status: 'blocked' }, { text: 'Export report', status: 'pending' }];
  const before = structuredClone(items);
  for (const language of ['en-US', 'zh-CN']) {
    const render = (rows, ended) => renderToStaticMarkup(createElement(ConversationTasks, { items: rows, ended, language }));
    const active = render(items,false), ended = render(items,true);
    assert.match(active, /<ul\b/);
    assert.equal((active.match(/<li\b/g) ?? []).length,4);
    assert.deepEqual([...active.matchAll(/data-status="([a-zA-Z]+)"/g)].map(m=>m[1]), items.map(t=>t.status));
    assert.doesNotMatch(active + ended, /<(?:button|a|input|ol)\b|tabindex=|role="button"/i);
    assert.match(active, /<strong>API v2<\/strong>/);
    assert.deepEqual(text(ended).match(/\d+/g), ['2','9110'], 'only the digits in the supplied task text may be displayed');
    assert.match(ended, language==='zh-CN'?/运行已结束/:/run ended/i);
    assert.match(ended, language==='zh-CN'?/未标记完成/:/not marked complete/i);
    assert.doesNotMatch(render([items[0]],true), /运行已结束|run ended/i);
    assert.doesNotMatch(render([],false), /<li\b|<button\b/);
  }
  assert.deepEqual(items,before);
});

test('outputs use one named disclosure without a numeric badge; loading and file targets are kept separate', async t => {
  const { ConversationOutputs } = await loadGuiModule(t, '/src/achbit-gui/layout/AchbitTaskPanel.tsx');
  const artifacts = ['North','South','East','West'].map(label=>({label,sessionId:'owner',artifactId:label,contentType:'text/plain',contentMode:'fixed',createdAt:'2026-01-01T00:00:00Z'}));
  const render = (expanded,loading=false,list=artifacts) => renderToStaticMarkup(createElement(ConversationOutputs, { artifacts:list,expanded,loading,language:'en-US',onExpandedChange(){},onOpen:async()=>{} }));
  for(const expanded of [false,true]) {
    const html=render(expanded);assert.match(html,new RegExp(`aria-expanded="${expanded}"`));
    assert.match(html,/aria-controls=/);assert.equal((html.match(/data-ui-action="conversation.artifacts.open"/g)??[]).length, expanded?4:3);
    assert.doesNotMatch(text(html),/\d/);
  }
  assert.doesNotMatch(render(false,false,artifacts.slice(0,3)),/aria-expanded/);
  assert.match(render(false,true),/role="status"/);
  assert.doesNotMatch(render(false,true),/conversation.artifacts.open/);
});
