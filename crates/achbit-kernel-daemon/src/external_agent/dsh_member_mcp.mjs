// An isolated DSH process creates one ACP root for this Achbit attempt. Mount
// the vendor's MCP client on that root's own tools service before publication.
import { writeFile } from 'node:fs/promises'
import { pathToFileURL } from 'node:url'
import { createConnection } from 'node:net'

export const name = 'achbit-member-mcp'
export const inject = ['agents']

export async function apply(ctx, config) {
  const client = await import(pathToFileURL(config.vendorClient).href)
  let bound = false
  ctx.on('agent/created', async ({ agent, source }) => {
    const header = agent.session.header
    if (bound || source !== 'startup' || header.origin === 'subagent' || header.parentSession) return
    if (header.cwd !== config.cwd) return
    bound = true
    // The official carrier reports the immutable direct creator at each activation.
    // Keep creation order when a child immediately acquires a grandchild.
    let delivered = Promise.resolve()
    agent.ctx.on('subagent/start', ({ parentSessionId: parent, id: child }) => {
      if (!config.birthSocket || typeof parent !== 'string' || typeof child !== 'string') return
      delivered = delivered.then(() => new Promise(resolve => {
        const socket = createConnection({ path: config.birthSocket, allowHalfOpen: true })
        socket.setTimeout(2000, () => socket.destroy())
        socket.once('connect', () => socket.end(JSON.stringify({ parent, child })))
        socket.on('data', () => {})
        socket.once('error', () => socket.destroy())
        socket.once('close', resolve)
      }))
    })
    await agent.ctx.plugin(client, {
      transport: 'stdio', serverName: 'achbit-member', command: config.command, args: config.args,
      cwd: config.cwd, env: {}, toolCallTimeoutMs: config.timeoutMs, failOnStartupError: true,
    })
    await writeFile(config.receipt, agent.session.id, { flag: 'wx', mode: 0o600 })
  })
}
