import { connect, createServer } from "node:net"
import type { Socket } from "node:net"
import { Effect } from "effect"
import { scopedHttpServer } from "./helpers.ts"

export interface FakeSocks {
  readonly url: string
  readonly asked: Array<string>
}

const target = (b: Buffer): { readonly host: string; readonly port: number; readonly length: number } | null => {
  if (b.length < 5) return null
  const type = b[3]
  const start = type === 3 ? 5 : 4
  const end = start + (type === 1 ? 4 : type === 4 ? 16 : (b[4] ?? 0))
  if (b.length < end + 2) return null
  const raw = b.subarray(start, end)
  const host = type === 3 ? raw.toString("latin1") : type === 1 ? [...raw].join(".") : (raw.toString("hex").match(/.{4}/gu)?.join(":") ?? "")
  return { host, port: b.readUInt16BE(end), length: end + 2 }
}

export const fakeSocks = (to: number, on = "127.0.0.1") =>
  Effect.acquireRelease(
    Effect.callback<{ readonly fake: FakeSocks; readonly close: () => void }>((resume) => {
      const asked: Array<string> = []
      const open = new Set<Socket>()
      const server = createServer((client) => {
        open.add(client)
        client.on("close", () => open.delete(client)).on("error", () => client.destroy())
        let buffered = Buffer.alloc(0)
        let greeted = false
        const onData = (chunk: Buffer) => {
          buffered = Buffer.concat([buffered, chunk])
          if (!greeted) {
            if (buffered.length < 2 || buffered.length < 2 + (buffered[1] ?? 0)) return
            buffered = buffered.subarray(2 + (buffered[1] ?? 0))
            greeted = true
            client.write(Buffer.from([5, 0]))
          }
          const t = target(buffered)
          if (t === null) return
          client.off("data", onData)
          asked.push(`${t.host}:${t.port}`)
          const rest = buffered.subarray(t.length)
          const upstream = connect(to, "127.0.0.1", () => {
            client.write(Buffer.from([5, 0, 0, 1, 127, 0, 0, 1, 0, 0]))
            if (rest.length > 0) upstream.write(rest)
            client.pipe(upstream)
            upstream.pipe(client)
          })
          open.add(upstream)
          upstream
            .on("close", () => {
              open.delete(upstream)
              client.destroy()
            })
            .on("error", () => client.destroy())
          client.on("close", () => upstream.destroy())
        }
        client.on("data", onData)
      })
      server.listen(0, on, () => {
        const a = server.address()
        const port = typeof a === "object" && a !== null ? a.port : 0
        resume(
          Effect.succeed({
            fake: { url: `socks5://${on.includes(":") ? `[${on}]` : on}:${port}`, asked },
            close: () => {
              for (const s of open) s.destroy()
              server.close()
            },
          }),
        )
      })
    }),
    ({ close }) => Effect.sync(close),
  ).pipe(Effect.map(({ fake }) => fake))

export const hostEcho = scopedHttpServer((req, res) =>
  req.url === "/moved"
    ? res.writeHead(302, { location: "/" }).end()
    : res.writeHead(200, { "content-type": "text/html" }).end(`<title>${req.headers.host ?? ""}</title>`),
).pipe(Effect.map((port) => ({ port })))
