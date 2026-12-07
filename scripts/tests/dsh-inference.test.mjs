// Run against the npm tree of the same DSH installation as the registered CLI.
// This offline contract supplies its own ephemeral account directory and in-process model.
import assert from 'node:assert/strict'
import { once } from 'node:events'
import { mkdtemp, rm } from 'node:fs/promises'
import { createConnection } from 'node:net'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'
import { after, before, test } from 'node:test'
import { accountProvider, apply, serve } from '../../crates/achbit-kernel-daemon/src/external_agent/dsh_inference.mjs'

const modules = process.env.DSH_TEST_NODE_MODULES
const options = { skip: !modules, timeout: 15000 }
const route = 'deepseek-account'
let directory, owned, client, server, issued, aborted, attachments
before(async () => {
  if (!modules) return
  directory = await mkdtemp(join(tmpdir(), 'dsh-model-test-'))
  process.env.HOME = directory
  process.env.DSH_HOME = directory
  owned = await accountProvider(modules, join(directory, 'unpopulated.yaml'))
  assert.equal((await owned.root.deepseekAccount.getState()).status, 'signed-out')
  assert.equal(owned.root.llm.listProviders()[0].id, route)
  const { Context } = await owned.official('cordis')
  const { default: Llm, LlmAdapter, LlmError } = await owned.official('dsh-llm')
  const root = new Context()
  await root.plugin(Llm)
  class Synthetic extends LlmAdapter {
    async listModels() { return [{ id: 'offline', provider: route, name: 'Fixture' }] }
    async resolveModel(provider, model) {
      if (model !== 'offline') throw new LlmError('Unknown test model', 'UNKNOWN_MODEL', { requestId: 'vendor-offline-1' })
      return { id: model, provider, name: 'Fixture', context: { contextWindow: 4096 } }
    }
    async *stream(req) {
      issued = req
      if (req.system === 'wait') {
        aborted = false
        try { yield { type: 'text-delta', index: 0, text: 'waiting' }; await delay(10000, null, { signal: req.signal }) }
        finally { aborted = req.signal.aborted }
        return
      }
      if (req.system === 'image') {
        const ref = { attachmentId: 'private-image' }
        const image = await root.get('attachments').readImageRequest(ref, { width: 1, height: 1 }, req.signal)
        assert.equal(Buffer.from(image.data).toString(), 'member image bytes')
      }
      for (const text of ['one', 'two']) yield { type: 'text-delta', index: 0, text }
      yield { type: 'finish', stopReason: 'stop' }
    }
  }
  root.llm.registerAdapter([route], new Synthetic())
  server = await serve(join(directory, 'model.sock'), { root, official: owned.official, boundModel: () => 'offline' })
  attachments = []
  const context = new Context()
  await context.plugin(Llm)
  const { Service } = await owned.official('cordis')
  await context.plugin(class Images extends Service {
    constructor(c) { super(c, 'attachments') }
    async readImageRequest(ref, target) {
      attachments.push({ ref, target })
      return { attachment: ref, bytes: 18, data: Buffer.from('member image bytes') }
    }
  })
  await apply(context, { modules, socket: join(directory, 'model.sock') })
  client = context.llm
})
after(async () => {
  if (!modules) return
  if (server) { server.close(); await once(server, 'close') }
  await owned?.root.fiber.dispose()
  await rm(directory, { recursive: true, force: true })
})
test('installed account, scoped discovery and vendor error identity', options, async () => {
  assert.deepEqual((await client.listModels(route)).map(m => m.id), ['offline'])
  assert.equal((await client.resolveModelInfo(route, 'offline')).context.contextWindow, 4096)
  await assert.rejects(client.resolveModelInfo(route, 'absent'), e => e.failure.requestId === 'vendor-offline-1' && e.failure.code === 'UNKNOWN_MODEL')
})
test('the original session, tools, controls and chunks cross the authenticated-provider boundary', options, async () => {
  const req = { provider: route, model: 'offline', system: 'image', messages: [], sessionId: 'owned-session', maxTokens: 30,
     tools: [{ name: 'member_only', description: 'fixture', inputSchema: { type: 'object' } }] }
  const chunks = await Array.fromAsync(client.stream(req))
  assert.deepEqual(chunks.map(c => c.text ?? c.type), ['one', 'two', 'finish'])
  assert.equal(issued.sessionId, req.sessionId)
  assert.equal(issued.maxTokens, req.maxTokens)
  assert.deepEqual(issued.tools, req.tools)
  assert.deepEqual(attachments, [{ ref: { attachmentId: 'private-image' }, target: { width: 1, height: 1 } }])
})
test('the member socket has no account, history or arbitrary endpoint API', options, async () => {
  for (const query of [{ op: 'account/getState' }, { op: 'session/read' },
    { op: 'stream', request: { provider: 'other-account', model: 'offline', messages: [] } },
    { op: 'stream', request: { provider: route, model: 'other-model', messages: [] } }]) {
    const socket = createConnection(join(directory, 'model.sock'))
    await once(socket, 'connect')
    const body = Buffer.from(JSON.stringify(query))
    const header = Buffer.alloc(4)
    header.writeUInt32BE(body.length)
    socket.write(Buffer.concat([header, body]))
    const bytes = Buffer.concat(await Array.fromAsync(socket))
    assert.equal(bytes.readUInt32BE(), bytes.length - 4)
    assert.deepEqual(JSON.parse(bytes.subarray(4)), {
      type: 'failure', failure: { code: 'TRANSPORT', message: 'DSH inference operation failed' },
    })
  }
})
test('cancelling the member stream aborts the same model call', options, async () => {
  const controller = new AbortController()
  const it = client.stream({ provider: route, model: 'offline', system: 'wait', messages: [], signal: controller.signal })[Symbol.asyncIterator]()
  assert.equal((await it.next()).value.text, 'waiting')
  controller.abort()
  await it.return()
  for (let i = 0; !aborted && i < 80; i++) await delay(20)
  assert.equal(aborted, true)
})
