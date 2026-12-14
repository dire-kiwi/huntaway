import * as NodeRuntime from "@effect/platform-node/NodeRuntime"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, Stream } from "effect"
import { writeSync } from "node:fs"
import { homedir } from "node:os"
import { runAdapter } from "./agents/codex/adapter/run.ts"
import { VERSION } from "./platform/ServerConfig.ts"

const writeAll = (fd: number, text: string) =>
  Effect.sync(() => {
    const bytes = Buffer.from(text, "utf8")
    for (let at = 0; at < bytes.length;) {
      try {
        at += writeSync(fd, bytes, at)
      } catch (e) {
        if (!(e instanceof Error && "code" in e && e.code === "EAGAIN")) return
      }
    }
  })

const specPath = process.argv[2]
const program = process.env["HUNTAWAY_CODEX_BIN"] ?? "codex"
const home = process.env["HOME"] ?? homedir()

NodeRuntime.runMain(
  Effect.gen(function* () {
    if (!specPath) return yield* Effect.fail("usage: huntaway codex-run <run dir>/codex.json")
    yield* runAdapter(specPath, {
      stdin: Stream.fromAsyncIterable(process.stdin, (e) => e),
      writeLine: (line) => writeAll(1, `${line}\n`),
      warn: (text) => writeAll(2, `${text}\n`),
      program,
      home,
      version: VERSION,
    }).pipe(Effect.scoped)
    return 0
  }).pipe(
    Effect.catch((e) => writeAll(2, `huntaway codex-run: ${typeof e === "string" ? e : e.reason}\n`).pipe(Effect.as(1))),
    Effect.flatMap((code) => Effect.sync(() => process.exit(code))),
    Effect.provide(NodeServices.layer),
  ),
)
