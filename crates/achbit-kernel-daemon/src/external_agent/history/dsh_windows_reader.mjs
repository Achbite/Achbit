import { once } from 'node:events';
import { createRequire } from 'node:module';
import { createInterface } from 'node:readline';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

// Use the registered DSH installation's passive persistence service. A read
// handle returns committed events, including historical formats supported by DSH.
const [entry, sessions, sessionId, expectedCwd] = process.argv.slice(2);
const resolve = createRequire(pathToFileURL(entry));
const load = name => import(pathToFileURL(resolve.resolve(name)).href);
const { Context } = await load('@deepseek-ai/cordis');
const persistence = await load('@deepseek-ai/dsh-session-persistence-jsonl');
const { isAppendSurfaceEvent } = await load('@deepseek-ai/dsh-session');

const root = new Context();
const plugin = root.plugin(persistence, { root: sessions });
const limit = 16 * 1024 * 1024;
async function send(message) {
  let line = JSON.stringify(message) + '\n';
  if (Buffer.byteLength(line) > limit) line = '{"error":"history_page_too_large"}\n';
  if (!process.stdout.write(line)) await once(process.stdout, 'drain');
}

try {
  await plugin;
  const handle = await root.get('sessionPersistence').open(sessionId, 'read');
  try {
    if (handle.access !== 'read' || handle.header.id !== sessionId || handle.id !== sessionId
        || typeof handle.header.cwd !== 'string' || path.relative(expectedCwd, handle.header.cwd) !== '') {
      await send({ error: 'history_session_or_workspace_mismatch' });
    } else {
      // Freeze one cut before paging. Group replacement surfaces with the
      // underlying message as DSH does for its session/events endpoint.
      const { events } = await handle.read();
      const cursor = events.length - 1;
      const requests = createInterface({ input: process.stdin, crlfDelay: Infinity });
      for await (const line of requests) {
        const { beforeSeq, throughSeq, maxMessages } = JSON.parse(line);
        if ((throughSeq !== undefined && throughSeq !== cursor) || maxMessages !== 25
            || (beforeSeq !== undefined && (!Number.isSafeInteger(beforeSeq) || beforeSeq < 0))) {
          await send({ error: 'history_invalid_cursor' });
          break;
        }
        const end = Math.min(beforeSeq ?? events.length, events.length);
        let count = 0;
        let start = 0;
        for (let i = end - 1; i >= 0; i--) {
          const event = events[i];
          if ((event.type === 'user/message' || event.type === 'assistant/message')
              && isAppendSurfaceEvent(event) && ++count === maxMessages) {
            start = event.seq;
            for (const source of event.sourceEventSeqs ?? []) start = Math.min(start, source);
            break;
          }
        }
        await send({
          records: events.slice(start, end).map(event => ({ type: 'event', event })),
          hasMore: start > 0, cursor,
        });
      }
    }
  } finally {
    await handle.close();
  }
} catch (error) {
  const missing = error?.constructor?.name === 'SessionPersistenceNotFoundError';
  await send({ error: missing ? 'history_session_missing' : 'history_vendor_read_failed' });
} finally {
  await plugin.dispose();
}
