import { spawnSync } from "node:child_process"
import { Effect, FileSystem, Layer, Option, Schema } from "effect"
import type { Duration } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { ProfileId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import { runsLayer } from "huntaway-server/src/Main.ts"
import type { ServerConfigShape } from "huntaway-server/src/platform/ServerConfig.ts"
import type { Run, RunKind } from "huntaway-server/src/runs/Run.ts"
import { RunDir } from "huntaway-server/src/runs/RunDir.ts"
import type { RunExit } from "huntaway-server/src/runs/RunDir.ts"
import { RunOutput } from "huntaway-server/src/runs/RunOutput.ts"
import { RunRepo } from "huntaway-server/src/runs/RunRepo.ts"
import { TestPlatform } from "./TestBoard.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const Json = Schema.fromJsonString(Schema.Unknown)

export const TestRuns = <E = never, R = never>(output?: Layer.Layer<RunOutput, E, R>, overrides: Partial<ServerConfigShape> = {}) =>
  runsLayer<E, R | RunRepo>(output ?? RunOutput.layerLog).pipe(Layer.provideMerge(TestPlatform(overrides)))

export const fakeTask = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient
  const random = yield* SecureRandom.SecureRandom
  const profile = ProfileId.make("p")
  const task = TaskId.make(yield* random.uuidV4())
  yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES (${profile}, 'p', ${AT})`
  yield* sql`INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
    VALUES (${task}, ${profile}, 'A task', 'in_progress', 1, ${AT}, ${AT}, ${AT})`
  return task
}).pipe(Effect.orDie)

export interface FakeAgentOptions {
  readonly task?: TaskId
  readonly kind?: RunKind
  readonly input?: boolean
  readonly output?: string
  readonly offset?: number
}

export interface FakeAgent {
  readonly run: Run
  readonly dir: string
  readonly write: (lines: ReadonlyArray<unknown>) => Effect.Effect<void>
  readonly writeRaw: (text: string) => Effect.Effect<void>
  readonly input: Effect.Effect<ReadonlyArray<unknown>>
  readonly inputClosed: Effect.Effect<boolean>
  readonly end: (exit?: RunExit) => Effect.Effect<void>
  readonly shimGone: Effect.Effect<void>
  readonly row: Effect.Effect<Run>
}

export const DEAD_PID = 999_999_999

export const fakeAgent = (options: FakeAgentOptions = {}) =>
  Effect.gen(function* () {
    const repo = yield* RunRepo
    const dir = yield* RunDir
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const task = options.task ?? (yield* fakeTask)
    const id = RunId.make(yield* random.uuidV4())
    yield* repo.insert({ id, task_id: task, kind: options.kind ?? "prompt", created_at: AT })
    yield* repo.setPhase(id, "running")
    if (options.offset !== undefined) yield* repo.saveOffset(id, options.offset)
    yield* dir.make(id)
    yield* dir.writeHeader(id)
    yield* dir.writePrompt(id, "")
    const path = dir.path(id)
    yield* fs.writeFileString(`${path}/out.jsonl`, options.output ?? "")
    if (options.input ?? true) yield* dir.createInput(id)
    const row = repo.get(id).pipe(Effect.flatMap((found) => (Option.isSome(found) ? Effect.succeed(found.value) : Effect.die(`run ${id} is gone`))))
    const writeRaw = (text: string) => fs.writeFileString(`${path}/out.jsonl`, text, { flag: "a" }).pipe(Effect.orDie)
    const encode = Schema.encodeEffect(Json)
    return {
      run: yield* row,
      dir: path,
      write: (lines) =>
        Effect.forEach(lines, (line) => (typeof line === "string" ? Effect.succeed(line) : encode(line)), { concurrency: 1 }).pipe(
          Effect.orDie,
          Effect.flatMap((encoded) => writeRaw(encoded.map((line) => `${line}\n`).join(""))),
        ),
      writeRaw,
      input: dir.input(id).pipe(
        Effect.flatMap((text) => Effect.forEach(text.split("\n").filter(Boolean), (line) => Schema.decodeEffect(Json)(line), { concurrency: 1 })),
        Effect.orDie,
      ),
      inputClosed: dir.inputClosed(id),
      end: (exit: RunExit = { code: 0, signal: null }) =>
        encode(exit).pipe(
          Effect.flatMap((text) => fs.writeFileString(`${path}/.exit.tmp`, text)),
          Effect.andThen(fs.rename(`${path}/.exit.tmp`, `${path}/exit`)),
          Effect.orDie,
        ),
      shimGone: fs.writeFileString(`${path}/shim.pid`, String(DEAD_PID)).pipe(Effect.orDie),
      row,
    } satisfies FakeAgent
  })

export const REPO_ROOT = decodeURIComponent(new URL("../../../", import.meta.url).pathname)
export const FAKE_CLAUDE = `${REPO_ROOT}packages/testing/bin/fake-claude`
export const FAKE_SSH = `${REPO_ROOT}packages/testing/bin/fake-ssh`
export const FAKE_CODEX = `${REPO_ROOT}packages/testing/bin/fake-codex`
export const FAKE_LSP = `${REPO_ROOT}packages/testing/bin/fake-lsp`
export const FAKE_ACP = `${REPO_ROOT}packages/testing/bin/fake-acp`

export const ensureShim = (): string | null =>
  spawnSync("cargo", ["build", "-q", "-p", "ia-shim"], { cwd: REPO_ROOT, stdio: "inherit" }).status === 0 ? `${REPO_ROOT}target/debug/ia-shim` : null

export const whileTicking = <A, E, R>(effect: Effect.Effect<A, E, R>, step: Duration.Input = "200 millis") =>
  Effect.raceFirst(effect, Effect.forever(TestClock.adjust(step).pipe(Effect.andThen(Effect.yieldNow))).pipe(Effect.andThen(Effect.never)))
