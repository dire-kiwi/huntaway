import * as NodeRuntime from "@effect/platform-node/NodeRuntime"
import * as NodeServices from "@effect/platform-node/NodeServices"
import { Effect, Stream } from "effect"
import { writeSync } from "node:fs"
import { listModels } from "./agents/acp/adapter/models.ts"
import { runAdapter } from "./agents/acp/adapter/run.ts"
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

const listing = process.argv[2] === "--list-models"
const specPath = listing ? process.argv[3] : process.argv[2]
const exe = process.env["HUNTAWAY_EXE"] || null
const geminiHome = process.env["GEMINI_HOME"] ?? ""
const home = process.env["HOME"] ?? ""
const transcriptHomes = [...(geminiHome !== "" ? [geminiHome] : []), ...(home !== "" ? [`${home}/.gemini`] : [])]
const writeLine = (line: string) => writeAll(1, `${line}\n`)
const warn = (text: string) => writeAll(2, `${text}\n`)

NodeRuntime.runMain(
  Effect.gen(function* () {
    if (!specPath) return yield* Effect.fail("usage: huntaway acp-run [--list-models] <spec.json>")
    yield* (
      listing
        ? listModels(specPath, { writeLine, warn, version: VERSION })
        : runAdapter(specPath, { stdin: Stream.fromAsyncIterable(process.stdin, (e) => e), writeLine, warn, version: VERSION, exe, transcriptHomes })
    ).pipe(Effect.scoped)
    return 0
  }).pipe(
    Effect.catch((e) =>
      writeAll(2, `huntaway acp-run: ${typeof e === "string" ? e : e.reason}\n`).pipe(Effect.as(typeof e !== "string" && e._tag === "SignInRequired" ? 3 : 1)),
    ),
    Effect.flatMap((code) => Effect.sync(() => process.exit(code))),
    Effect.provide(NodeServices.layer),
  ),
)
