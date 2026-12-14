import { Effect, FileSystem } from "effect"
import { createServer } from "node:http"
import type { IncomingMessage, ServerResponse } from "node:http"
import { tempDir } from "./TestBoard.ts"

export const scopedHttpServer = (handler: (req: IncomingMessage, res: ServerResponse, body: Buffer) => void) =>
  Effect.acquireRelease(
    Effect.callback<{ readonly port: number; readonly server: ReturnType<typeof createServer> }>((resume) => {
      const server = createServer((req, res) => {
        const chunks: Array<Buffer> = []
        req.on("data", (c: Buffer) => chunks.push(c))
        req.on("end", () => handler(req, res, Buffer.concat(chunks)))
      })
      server.listen(0, "127.0.0.1", () => {
        const a = server.address()
        resume(Effect.succeed({ port: typeof a === "object" && a !== null ? a.port : 0, server }))
      })
    }),
    ({ server }) =>
      Effect.callback<void>((resume) => {
        server.closeAllConnections()
        server.close(() => resume(Effect.void))
      }),
  ).pipe(Effect.map(({ port }) => port))

export const fakeBin = (name: string, envVar: string, envVal: string, target: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dir = yield* tempDir
    const bin = `${dir}/${name}`
    yield* fs.writeFileString(bin, `#!/bin/sh\n${envVar}='${envVal.replaceAll("{dir}", dir)}' exec '${target}' "$@"\n`)
    yield* fs.chmod(bin, 0o755)
    return { dir, bin }
  }).pipe(Effect.orDie)
