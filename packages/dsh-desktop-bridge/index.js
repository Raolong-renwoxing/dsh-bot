import { readFile } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'

export const name = 'dsh-bot-desktop-bridge'
export const inject = ['connection', 'typertGateway']

const BACKOFF_MS = [2000, 5000, 10000]

function resolveDshHome() {
  const fromEnv = process.env.DSH_HOME?.trim()
  return fromEnv ? path.resolve(fromEnv) : path.join(os.homedir(), '.dsh')
}

function emptyUplink() {
  return {
    async next() {
      return { value: undefined, done: true }
    },
    async return() {
      return { value: undefined, done: true }
    },
    [Symbol.asyncIterator]() {
      return this
    },
  }
}

async function readBridgeConfig(overrides = {}) {
  const dshHome = resolveDshHome()
  let port = overrides.port
  let token = overrides.token

  if (!port || !token) {
    try {
      const cfgPath = path.join(dshHome, 'dsh-bot', 'app-config.json')
      const raw = await readFile(cfgPath, 'utf8')
      const parsed = JSON.parse(raw)
      if (!port && Number.isInteger(parsed?.mcp?.port) && parsed.mcp.port > 0) {
        port = parsed.mcp.port
      }
      if (!token && typeof parsed?.mcp?.token === 'string') {
        token = parsed.mcp.token.trim()
      }
    } catch {
      // DSH Bot desktop app may not have written app-config.json yet.
    }
  }

  return {
    host: overrides.host || '127.0.0.1',
    port: port || 3091,
    token: token || '',
    dshHome,
  }
}

function serializeError(error) {
  if (!error) return 'unknown error'
  if (typeof error === 'string') return error
  if (typeof error.message === 'string' && error.message.length > 0) {
    return error.code ? `${error.code}: ${error.message}` : error.message
  }
  try {
    return JSON.stringify(error)
  } catch {
    return String(error)
  }
}

export function apply(ctx, config = {}) {
  const logger = ctx.logger?.('dsh-bot-desktop-bridge') ?? console
  let disposed = false
  let activeWs = null
  let activePeer = null
  let reconnectTimer = null
  let attempt = 0
  const activeStreams = new Map()
  const activeRpcs = new Set()

  function clearTimer() {
    if (reconnectTimer !== null) {
      clearTimeout(reconnectTimer)
      reconnectTimer = null
    }
  }

  function safeSend(ws, payload) {
    if (!ws || ws.readyState !== globalThis.WebSocket.OPEN) return
    try {
      ws.send(JSON.stringify(payload))
    } catch {
      // Ignore send failure on closing socket.
    }
  }

  async function cleanupConnection() {
    for (const ac of activeStreams.values()) {
      try { ac.abort() } catch {}
    }
    activeStreams.clear()
    for (const ac of activeRpcs.values()) {
      try { ac.abort() } catch {}
    }
    activeRpcs.clear()

    const peer = activePeer
    activePeer = null
    if (peer) {
      try {
        await peer.dispose?.()
      } catch {
        // Ignore peer disposal errors during shutdown.
      }
    }
  }

  function scheduleReconnect() {
    if (disposed || reconnectTimer !== null) return
    const delay = BACKOFF_MS[Math.min(attempt, BACKOFF_MS.length - 1)]
    attempt += 1
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null
      void connect()
    }, delay)
  }

  function openGatewayStream(ws, peer, streamId, endpoint, args) {
    if (activeStreams.has(streamId)) {
      try { activeStreams.get(streamId).abort() } catch {}
      activeStreams.delete(streamId)
    }
    const ac = new AbortController()
    activeStreams.set(streamId, ac)

    ;(async () => {
      try {
        const iterable = await ctx.typertGateway.wireStream.open(
          endpoint,
          { args: args ?? {} },
          emptyUplink(),
          peer,
          ac.signal,
        )
        for await (const item of iterable) {
          if (ac.signal.aborted || ws !== activeWs) break
          if (streamId === '$events' && item?.type === 'ready') {
            safeSend(ws, {
              type: 'hello',
              clientId: item.clientId || 'desktop-bridge',
              hostHome: item?.host?.home || resolveDshHome(),
            })
          }
          safeSend(ws, {
            type: 'stream-item',
            streamId,
            value: item,
          })
        }
        if (!ac.signal.aborted && ws === activeWs) {
          safeSend(ws, { type: 'stream-end', streamId })
        }
      } catch (error) {
        if (!ac.signal.aborted && ws === activeWs) {
          safeSend(ws, {
            type: 'stream-error',
            streamId,
            error: serializeError(error),
          })
        }
      } finally {
        if (activeStreams.get(streamId) === ac) {
          activeStreams.delete(streamId)
        }
      }
    })()
  }

  async function handleRpc(ws, peer, msg) {
    const id = msg?.id
    const endpoint = msg?.endpoint
    if (!id || !endpoint) return
    const ac = new AbortController()
    activeRpcs.add(ac)
    try {
      const result = await ctx.typertGateway.dispatchRpc(
        endpoint,
        { args: msg.args ?? {} },
        ac.signal,
        peer,
      )
      if (result && result.ok === true) {
        safeSend(ws, { type: 'rpc-result', id, ok: true, value: result.value ?? null })
      } else {
        safeSend(ws, {
          type: 'rpc-result',
          id,
          ok: false,
          error: serializeError(result?.error ?? 'RPC failed'),
        })
      }
    } catch (error) {
      safeSend(ws, {
        type: 'rpc-result',
        id,
        ok: false,
        error: serializeError(error),
      })
    } finally {
      activeRpcs.delete(ac)
    }
  }

  async function connect() {
    if (disposed) return
    if (typeof globalThis.WebSocket !== 'function') {
      logger.warn('当前 Node 运行时缺少内置 WebSocket，无法连接到 DSH Bot')
      return
    }

    const cfg = await readBridgeConfig(config)
    const query = cfg.token ? `?token=${encodeURIComponent(cfg.token)}` : ''
    const url = `ws://${cfg.host}:${cfg.port}/bridge${query}`

    let ws
    try {
      ws = new globalThis.WebSocket(url)
    } catch (error) {
      logger.debug?.(`创建桥接 WebSocket 失败：${serializeError(error)}`)
      scheduleReconnect()
      return
    }

    activeWs = ws

    ws.addEventListener('open', () => {
      if (disposed || ws !== activeWs) {
        try { ws.close() } catch {}
        return
      }
      attempt = 0
      const peer = ctx.connection.createPeer({
        principal: { kind: 'owner' },
        interactions: 'answer',
      })
      activePeer = peer
      logger.info?.(`已桥接到 DSH Bot 桌面端 (${cfg.host}:${cfg.port})`)

      safeSend(ws, {
        type: 'hello',
        clientId: 'desktop-bridge',
        hostHome: cfg.dshHome,
      })

      openGatewayStream(ws, peer, '$events', '$events', {})
      openGatewayStream(ws, peer, '$workspaces', 'workspace/follow', {})
    })

    ws.addEventListener('message', (event) => {
      if (disposed || ws !== activeWs || !activePeer) return
      let msg
      try {
        msg = JSON.parse(typeof event.data === 'string' ? event.data : String(event.data))
      } catch {
        return
      }
      switch (msg?.type) {
        case 'ping':
          safeSend(ws, { type: 'pong' })
          break
        case 'rpc':
          void handleRpc(ws, activePeer, msg)
          break
        case 'stream-open':
          if (msg.streamId && msg.endpoint) {
            openGatewayStream(ws, activePeer, msg.streamId, msg.endpoint, msg.args)
          }
          break
        case 'stream-cancel': {
          const ac = activeStreams.get(msg.streamId)
          if (ac) {
            activeStreams.delete(msg.streamId)
            try { ac.abort() } catch {}
          }
          break
        }
        default:
          break
      }
    })

    const onEnd = () => {
      if (ws !== activeWs) return
      activeWs = null
      void cleanupConnection()
      if (!disposed) {
        scheduleReconnect()
      }
    }

    ws.addEventListener('close', onEnd)
    ws.addEventListener('error', () => {
      // close event will follow and trigger reconnect.
    })
  }

  ctx.effect(() => {
    void connect()
    return async () => {
      disposed = true
      clearTimer()
      const ws = activeWs
      activeWs = null
      if (ws) {
        try { ws.close() } catch {}
      }
      await cleanupConnection()
    }
  }, 'dsh-bot-desktop-bridge: ws bridge')
}
