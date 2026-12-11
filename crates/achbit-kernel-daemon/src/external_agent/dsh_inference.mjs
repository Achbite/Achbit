// Installed twice: Cordis loads this adapter inside the private ACP member, while
// the Host starts its embedded bytes directly in a separate official-provider process.
import { AsyncLocalStorage } from 'node:async_hooks'
import { once } from 'node:events'
import { createRequire } from 'node:module'
import { createConnection, createServer } from 'node:net'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { pathToFileURL } from 'node:url'

const provider = 'deepseek-account'
const frameLimit = 64 * 1024 * 1024

// Length framing preserves arbitrary streamed text and handles a header split across reads.
async function* frames(socket) {
  let header = Buffer.alloc(4), headerAt = 0, body, at = 0
  for await (const chunk of socket) {
    for (let offset = 0; offset < chunk.length;) {
      if (!body) {
        const n = chunk.copy(header, headerAt, offset, offset + 4 - headerAt)
        headerAt += n
        offset += n
        if (headerAt < 4) continue
        const length = header.readUInt32BE()
        if (!length || length > frameLimit) throw Error('dsh_inference_frame_invalid')
        body = Buffer.allocUnsafe(length)
        at = 0
      }
      const n = chunk.copy(body, at, offset, offset + body.length - at)
      offset += n
      at += n
      if (at === body.length) {
        const value = JSON.parse(body.toString('utf8'))
        body = undefined
        headerAt = 0
        yield value
      }
    }
  }
  if (body || headerAt) throw Error('dsh_inference_incomplete')
}
async function send(socket, value) {
  const body = Buffer.from(JSON.stringify(value))
  if (!body.length || body.length > frameLimit) throw Error('dsh_inference_frame_invalid')
  const header = Buffer.alloc(4)
  header.writeUInt32BE(body.length)
  await new Promise((resolve, reject) => socket.write(Buffer.concat([header, body]), error => error ? reject(error) : resolve()))
}

function vendor(modules) {
  const fromInstall = createRequire(join(modules, '@deepseek-ai/dsh/package.json'))
  return name => import(pathToFileURL(fromInstall.resolve('@deepseek-ai/' + name)).href)
}

// Each caller opens one channel. Closing it cancels the corresponding official HTTP stream.
async function* exchange(config, input, signal, attachmentStore) {
  signal?.throwIfAborted()
  const socket = createConnection(config.socket)
  const abort = () => socket.destroy()
  signal?.addEventListener('abort', abort, { once: true })
  try {
    await once(socket, 'connect', { signal })
    await send(socket, input)
    for await (const reply of frames(socket)) {
      signal?.throwIfAborted()
      if (reply.type === 'done') return
      if (reply.type === 'failure') {
        const { LlmError } = await vendor(config.modules)('dsh-llm')
        throw LlmError.fromFailure(reply.failure)
      }
      if (reply.type === 'image') {
        if (!attachmentStore) throw Error('dsh_inference_attachment_unavailable')
        const image = await attachmentStore.readImageRequest(reply.ref, reply.target, signal)
        await send(socket, { type: 'image', value: { ...image, data: Buffer.from(image.data).toString('base64') } })
      } else if (reply.type === 'value') {
        yield reply.value
      } else {
        throw Error('dsh_inference_protocol_invalid')
      }
    }
    signal?.throwIfAborted()
    throw Error('dsh_inference_disconnected')
  } finally {
    signal?.removeEventListener('abort', abort)
    socket.destroy()
  }
}

export const name = 'achbit-dsh-inference'
export const inject = ['llm']
export async function apply(ctx, config) {
  const { LlmAdapter } = await vendor(config.modules)('dsh-llm')
  async function single(input, signal) {
    let result
    for await (const value of exchange(config, input, signal)) result = value
    return result
  }
  class MemberProvider extends LlmAdapter {
    providerInfo() { return { id: provider, name: 'DeepSeek Account' } }
    listModels() { return single({ op: 'models' }) }
    resolveModel(_provider, model, signal) { return single({ op: 'resolve', model }, signal) }
    stream(options) {
      const { signal, ...request } = options
      return exchange(config, { op: 'stream', request }, signal, ctx.get('attachments'))
    }
  }
  ctx.llm.registerAdapter([provider], new MemberProvider())
}

// The peer is allowed model discovery, resolution and inference on this single route.
// It cannot name a credential, endpoint, plugin, local file or session to read.
export async function serve(socketPath, ctx) {
  const current = new AsyncLocalStorage()
  const { Service } = await ctx.official('cordis')
  class MemberAttachments extends Service {
    constructor(c) { super(c, 'attachments') }
    imageHostPath() { return undefined }
    fileHostPath() { return undefined }
    async readImageRequest(ref, target, signal) {
      signal?.throwIfAborted()
      const { socket, input } = current.getStore()
      await send(socket, { type: 'image', ref, target })
      const next = await input.next()
      if (next.done || next.value?.type !== 'image' || next.value.value?.attachment?.attachmentId !== ref.attachmentId) {
        throw Error('dsh_inference_attachment_invalid')
      }
      const data = Buffer.from(next.value.value.data, 'base64')
      if (data.length !== next.value.value.bytes) throw Error('dsh_inference_attachment_invalid')
      return { ...next.value.value, data }
    }
  }
  await ctx.root.plugin(MemberAttachments)
  const server = createServer(socket => {
    const cancellation = new AbortController()
    const closed = () => cancellation.abort()
    socket.on('error', closed)
    socket.on('end', closed)
    socket.on('close', closed)
    const input = frames(socket)
    current.run({ socket, input }, async () => {
      try {
        const { value: query } = await input.next()
        const signal = cancellation.signal
        if (query?.op === 'models') {
          await send(socket, { type: 'value', value: await ctx.root.llm.listModels(provider) })
        } else if (query?.op === 'resolve' && typeof query.model === 'string') {
          await send(socket, { type: 'value', value: await ctx.root.llm.resolveModelInfo(provider, query.model, signal) })
        } else if (query?.op === 'stream' && query.request?.provider === provider &&
                   typeof query.request.model === 'string' && query.request.model === ctx.boundModel() &&
                   Array.isArray(query.request.messages)) {
          const { model, reasoningEffort, messages, system, tools, toolHistory, temperature, maxTokens, stop, sessionId, purpose } = query.request
          const prepared = await ctx.root.llm.prepareCall({ provider, model, reasoningEffort, temperature, maxTokens, stop }, signal)
          for await (const value of prepared.stream({ ...prepared.config, messages, system, tools, toolHistory, sessionId, purpose, signal })) {
            await send(socket, { type: 'value', value })
          }
        } else {
          throw Error('dsh_inference_operation_invalid')
        }
        await send(socket, { type: 'done' })
      } catch (error) {
        if (!socket.destroyed) {
          // Vendor failure metadata is safe for model consumption. Never copy an arbitrary exception
          // stack, filesystem path, remote header or response body into the model's session.
          const f = error?.failure
          const failure = {
            code: typeof f?.code === 'string' ? f.code : 'TRANSPORT',
            message: typeof f?.message === 'string' ? f.message : 'DSH inference operation failed',
            ...(Number.isInteger(f?.status) ? { status: f.status } : {}),
            ...(typeof f?.requestId === 'string' ? { requestId: f.requestId } : {}),
            ...(Number.isFinite(f?.providerRetryAfterMs) ? { providerRetryAfterMs: f.providerRetryAfterMs } : {}),
            ...(Number.isInteger(f?.offloadImages) ? { offloadImages: f.offloadImages } : {}),
          }
          await send(socket, { type: 'failure', failure }).catch(() => {})
        }
      } finally {
        socket.end()
      }
    })
  })
  server.listen(socketPath)
  await once(server, 'listening')
  return server
}

export async function accountProvider(modules, credentialPath) {
  const official = vendor(modules)
  const { Context } = await official('cordis')
  const root = new Context()
  // Load from the registered npm installation only. No project or member Cordis overlays,
  // filesystem, shell, sessions, tools, browsers or model-selected extensions run here.
  for (const [name, config] of [
    ['dsh-credentials-local', { path: credentialPath }],
    ['dsh-authorization', {}], ['dsh-deepseek-account', {}], ['dsh-llm', {}],
    ['dsh-llm-deepseek-account', {}],
  ]) {
    const plugin = await official(name)
    await root.plugin(plugin.default ?? plugin, config)
  }
  return { root, official }
}

if (process.argv[1] === 'achbit-dsh-provider') {
  const [, , modules, credentialPath, socketPath] = process.argv
  try {
    const ctx = await accountProvider(modules, credentialPath)
    let boundModel
    ctx.boundModel = () => boundModel
    const server = await serve(socketPath, ctx)
    process.stdout.write('ready\n')
    // A killed Host closes the only controlling pipe. Terminate any active model streams.
    const control = createInterface({ input: process.stdin })
    control.on('line', line => {
      try {
        const { model } = JSON.parse(line)
        if (typeof model !== 'string' || !model || (boundModel && model !== boundModel)) throw Error()
        boundModel = model
        process.stdout.write('bound\n')
      } catch { process.stdout.write('rejected\n') }
    })
    control.once('close', () => { server.close(); process.exit(0) })
  } catch {
    process.exitCode = 1
    process.exit(1)
  }
}
