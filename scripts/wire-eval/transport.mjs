// Transparent TCP byte-counting proxy, scratch test-server control, and WS/HTTP RPC clients (HE-159).
import { execFileSync } from "node:child_process"
import { createRequire } from "node:module"
import http from "node:http"
import net from "node:net"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import zlib from "node:zlib"

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..")
const requireFromServer = createRequire(join(root, "apps/server/package.json"))
const { WebSocket } = await import(requireFromServer.resolve("@effect/platform-node/NodeWS"))

// ---- TCP byte-counting proxy -------------------------------------------------------------------------------------

export function startTcpProxy(targetPort) {
  return new Promise((resolvePromise, rejectPromise) => {
    const stats = {
      txBytes: 0,
      rxBytes: 0,
      connections: 0,
      reset() {
        this.txBytes = 0
        this.rxBytes = 0
      },
    }
    const sockets = new Set()
    const server = net.createServer((clientSocket) => {
      stats.connections += 1
      const upstream = net.connect({ host: "127.0.0.1", port: targetPort })
      sockets.add(clientSocket)
      sockets.add(upstream)
      clientSocket.on("data", (chunk) => {
        stats.txBytes += chunk.byteLength
        if (!upstream.destroyed) upstream.write(chunk)
      })
      upstream.on("data", (chunk) => {
        stats.rxBytes += chunk.byteLength
        if (!clientSocket.destroyed) clientSocket.write(chunk)
      })
      const closeBoth = () => {
        sockets.delete(clientSocket)
        sockets.delete(upstream)
        if (!clientSocket.destroyed) clientSocket.destroy()
        if (!upstream.destroyed) upstream.destroy()
      }
      clientSocket.on("end", () => upstream.end())
      upstream.on("end", () => clientSocket.end())
      clientSocket.on("error", closeBoth)
      upstream.on("error", closeBoth)
      clientSocket.on("close", () => sockets.delete(clientSocket))
      upstream.on("close", () => sockets.delete(upstream))
    })
    server.on("error", rejectPromise)
    server.listen(0, "127.0.0.1", () => {
      const address = server.address()
      resolvePromise({
        port: address.port,
        stats,
        close: () =>
          new Promise((done) => {
            for (const s of sockets) s.destroy()
            server.close(() => done())
          }),
      })
    })
  })
}

// ---- test server helpers -----------------------------------------------------------------------------------------

export function startTestServer(extraArgs = []) {
  const out = execFileSync(join(root, "scripts/test-server.sh"), ["start", "--no-agents", ...extraArgs], {
    cwd: root,
    encoding: "utf8",
  })
  const vars = Object.fromEntries([...out.matchAll(/^export (HUNTAWAY_TEST_\w+)=(.*)$/gm)].map((m) => [m[1], m[2]]))
  const url = vars.HUNTAWAY_TEST_URL
  const token = vars.HUNTAWAY_TEST_TOKEN
  const dataDir = vars.HUNTAWAY_TEST_DATA_DIR
  if (!url || !token || !dataDir) throw new Error(`unexpected test-server.sh output:\n${out}`)
  const port = Number(new URL(url).port)
  return { url, port, token, dataDir }
}

export function restartTestServer(dataDir) {
  execFileSync(join(root, "scripts/test-server.sh"), ["restart", dataDir], { cwd: root, encoding: "utf8" })
}

export function stopTestServer(dataDir) {
  execFileSync(join(root, "scripts/test-server.sh"), ["stop", dataDir], { cwd: root, encoding: "utf8" })
}

// ---- RPC over WebSocket & HTTP clients ---------------------------------------------------------------------------

export class WsRpcClient {
  constructor(url, token, { perMessageDeflate = true } = {}) {
    this.url = url
    this.token = token
    this.perMessageDeflate = perMessageDeflate
    this.ws = null
    this.nextId = 1
    this.buffer = ""
    this.handlers = new Map()
    this.rawFramesRx = 0
    this.rawPayloadRxBytes = 0
    this.rawPayloadTxBytes = 0
  }

  connect() {
    return new Promise((resolvePromise, rejectPromise) => {
      const ws = new WebSocket(this.url, { perMessageDeflate: this.perMessageDeflate, maxPayload: 512 * 1024 * 1024 })
      this.ws = ws
      ws.once("open", () => resolvePromise(ws.extensions))
      ws.once("error", rejectPromise)
      ws.on("message", (data) => {
        const text = typeof data === "string" ? data : data.toString("utf8")
        this.rawFramesRx += 1
        this.rawPayloadRxBytes += Buffer.byteLength(text, "utf8")
        this.buffer += text
        let nl = this.buffer.indexOf("\n")
        while (nl !== -1) {
          const line = this.buffer.slice(0, nl)
          this.buffer = this.buffer.slice(nl + 1)
          if (line.length > 0) {
            const msg = JSON.parse(line)
            this._dispatch(msg)
          }
          nl = this.buffer.indexOf("\n")
        }
      })
    })
  }

  _send(obj) {
    const line = `${JSON.stringify(obj)}\n`
    this.rawPayloadTxBytes += Buffer.byteLength(line, "utf8")
    this.ws.send(line)
  }

  _dispatch(msg) {
    if (msg._tag === "Pong") return
    const h = this.handlers.get(String(msg.requestId))
    if (!h) return
    if (msg._tag === "Chunk") {
      this._send({ _tag: "Ack", requestId: msg.requestId })
      for (const value of msg.values) h.onValue(value)
    } else if (msg._tag === "Exit") {
      this.handlers.delete(String(msg.requestId))
      if (msg.exit?._tag === "Success") h.onDone(msg.exit.value)
      else h.onError(new Error(`RPC failed: ${JSON.stringify(msg.exit)}`))
    }
  }

  call(tag, payload = null) {
    const id = String(this.nextId++)
    return new Promise((resolvePromise, rejectPromise) => {
      this.handlers.set(id, { onValue: () => {}, onDone: resolvePromise, onError: rejectPromise })
      this._send({
        _tag: "Request",
        id,
        tag,
        payload,
        headers: this.token ? [["authorization", `Bearer ${this.token}`]] : [],
      })
    })
  }

  stream(tag, payload, onValue) {
    const id = String(this.nextId++)
    let doneResolve
    let doneReject
    const done = new Promise((r, j) => {
      doneResolve = r
      doneReject = j
    })
    this.handlers.set(id, { onValue, onDone: doneResolve, onError: doneReject })
    this._send({
      _tag: "Request",
      id,
      tag,
      payload,
      headers: this.token ? [["authorization", `Bearer ${this.token}`]] : [],
    })
    return {
      id,
      done,
      interrupt: () => {
        this.handlers.delete(id)
        if (this.ws.readyState === WebSocket.OPEN) this._send({ _tag: "Interrupt", requestId: id })
      },
    }
  }

  resetCounters() {
    this.rawFramesRx = 0
    this.rawPayloadRxBytes = 0
    this.rawPayloadTxBytes = 0
  }

  close() {
    return new Promise((done) => {
      if (!this.ws || this.ws.readyState === WebSocket.CLOSED) return done()
      this.ws.once("close", () => done())
      this.ws.close(1000)
    })
  }
}

export function httpRpcCall(port, token, tag, payload = null, acceptEncoding = "br, gzip") {
  return new Promise((resolvePromise, rejectPromise) => {
    const body = `${JSON.stringify({ _tag: "Request", id: "1", tag, payload, headers: [["authorization", `Bearer ${token}`]] })}\n`
    const req = http.request(
      {
        host: "127.0.0.1",
        port,
        path: "/api/rpc",
        method: "POST",
        headers: {
          "content-type": "application/x-ndjson",
          "accept-encoding": acceptEncoding,
          "content-length": Buffer.byteLength(body),
        },
      },
      (res) => {
        const chunks = []
        res.on("data", (c) => chunks.push(c))
        res.on("end", () => {
          const raw = Buffer.concat(chunks)
          const enc = res.headers["content-encoding"] || "identity"
          let decoded = raw
          if (enc === "br") decoded = zlib.brotliDecompressSync(raw)
          else if (enc === "gzip") decoded = zlib.gunzipSync(raw)
          else if (enc === "deflate") decoded = zlib.inflateSync(raw)
          resolvePromise({
            status: res.statusCode,
            encoding: enc,
            wireBodyBytes: raw.byteLength,
            decodedBodyBytes: decoded.byteLength,
          })
        })
      },
    )
    req.on("error", rejectPromise)
    req.end(body)
  })
}
