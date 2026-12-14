import assert from 'node:assert/strict';
import { journalReading } from '../gui-projection-contract.mjs';
import { readConversation as readJournalPage } from '../../../session-core/dist/local-agent/conversationRead.js';

export async function journalPageResponse(journal, sessionId, init) {
  assert.equal(init.method, 'POST');
  const q=JSON.parse(init.body);
  return Response.json({ ok:true, data:['transcript','overview'].includes(q.view)?await journalReading(journal,sessionId,q):await readJournalPage(journal,{...q,sessionId}) });
}
