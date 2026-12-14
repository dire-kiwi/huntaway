import { assert } from "@effect/vitest"
import { DateTime, Effect, Layer } from "effect"
import { Mac } from "effect/crypto"
import { SqlClient } from "effect/sql"
import type { SqlError } from "effect/sql"
import { TestClock } from "effect/testing"
import { Timestamp } from "@huntaway/contracts"
import type { AutomationRun, NewAutomation, Profile, Project, Task } from "@huntaway/contracts"
import { tempDir, TestBoard } from "@huntaway/testing"
import type { ServerConfigShape } from "../../platform/ServerConfig.ts"
import { Profiles } from "../../profiles/Profiles.ts"
import { Projects } from "../../projects/Projects.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { AutomationRepo } from "../AutomationRepo.ts"
import type { StoredAutomation, StoredRun } from "../AutomationRepo.ts"
import { Automations } from "../Automations.ts"
import { Scheduler } from "../Scheduler.ts"
import { fromLocal, isoOf, naive, parseTime } from "../schedule.ts"
import { Webhooks } from "../Webhooks.ts"
import type { WebhookAnswer } from "../Webhooks.ts"

export const NZ = DateTime.zoneMakeNamedUnsafe("Pacific/Auckland")
export const utc = (s: string): number => parseTime(s) ?? assert.fail(`not a time: ${s}`)
export const NOW = utc("2026-10-01T00:00:00Z")
export const nz = (s: string): number => {
  const [d = "", t = ""] = s.split(" ")
  const [y = 0, mo = 0, da = 0] = d.split("-").map(Number)
  const [h = 0, mi = 0] = t.split(":").map(Number)
  return fromLocal(NZ, naive(y, mo, da, h, mi) ?? assert.fail(s)) ?? assert.fail(s)
}

export const boardLayer = (config: Partial<ServerConfigShape> = {}) => TestBoard(config).pipe(Layer.provide(DateTime.layerCurrentZone(NZ)))
export const atNow = <A, E, R>(effect: Effect.Effect<A, E, R>) => TestClock.setTime(NOW).pipe(Effect.andThen(effect))

export const MINUTE = 60_000
export const HOUR = 60 * MINUTE
export const DAY = 24 * HOUR

export const profile = (name: string) => Effect.flatMap(Profiles, (p) => p.create({ name })).pipe(Effect.orDie)
export const project = (p: Profile, name: string, key: string) =>
  Effect.flatMap(tempDir, (dir) => Effect.flatMap(Projects, (ps) => ps.create({ profile_id: p.id, name, key, repo_path: `${dir}/${name}` }))).pipe(Effect.orDie)
export const setup = Effect.flatMap(profile("work"), (p) => Effect.map(project(p, "web", "WEB"), (proj) => ({ profile: p, project: proj })))

export const create = (p: Project, input: NewAutomation) => Effect.flatMap(Automations, (a) => a.create({ _tag: "Project", id: p.id }, input))
export const update = (id: string, patch: Parameters<Automations["Service"]["update"]>[1]) => Effect.flatMap(Automations, (a) => a.update(id, patch))
export const runNow = (id: string, test: Parameters<Automations["Service"]["runNow"]>[1] = {}) => Effect.flatMap(Automations, (a) => a.runNow(id, test))
export const get = (a: Pick<StoredAutomation, "id">) => Effect.flatMap(AutomationRepo, (r) => r.get(a.id)).pipe(Effect.map((x) => x ?? assert.fail("gone")))
export const reason = <A, E extends { readonly _tag: string }, R>(self: Effect.Effect<A, E, R>) =>
  Effect.map(Effect.flip(self), (e) =>
    "detail" in e && typeof e.detail === "string" ? e.detail : "reason" in e && typeof e.reason === "string" ? e.reason : e._tag,
  )

export const tasksOf = (p: Project) =>
  Effect.flatMap(TaskRepo, (r) => r.projectTasks(p.id)).pipe(Effect.map((all) => all.filter((t) => t.kind === "task").toSorted((a, b) => a.number - b.number)))
export const runsOf = (a: Pick<StoredAutomation, "id">) => Effect.flatMap(AutomationRepo, (r) => r.runs(a.id, 5000)).pipe(Effect.map((rs) => rs.toReversed()))
export const statuses = (a: Pick<StoredAutomation, "id">) => Effect.map(runsOf(a), (runs) => runs.map((r) => r.status))
export const lastRun = (a: Pick<StoredAutomation, "id">) => Effect.map(runsOf(a), (runs) => runs.at(-1) ?? assert.fail("no run"))
export const setNext = (a: Pick<StoredAutomation, "id">, at: number) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) => sql`UPDATE automations SET next_run_at = ${isoOf(at)} WHERE id = ${a.id}`).pipe(Effect.orDie, Effect.asVoid)
export const sqlRun = (statement: (sql: SqlClient.SqlClient) => Effect.Effect<unknown, SqlError.SqlError>) =>
  Effect.flatMap(SqlClient.SqlClient, statement).pipe(Effect.orDie, Effect.asVoid)
export const tick = (now: number) => Effect.flatMap(Scheduler, (s) => s.tick(now))
export const run = (id: string) => Effect.flatMap(AutomationRepo, (r) => r.getRun(id)).pipe(Effect.map((x) => x ?? assert.fail(`no run ${id}`)))

export const deliver = (
  a: { readonly id: string; readonly token: string },
  headers: Readonly<Record<string, string>>,
  body: string,
  contentType = "application/json",
) => Effect.flatMap(Webhooks, (w) => w.deliver(a.id, a.token, { "content-type": contentType, ...headers }, null, new TextEncoder().encode(body)))

export const ran = (answer: WebhookAnswer) =>
  Effect.gen(function* () {
    assert.strictEqual(answer.body["status"], "running", `answered ${answer.status}`)
    yield* (yield* Automations).idle
    return yield* run(String(answer.body["run"]))
  })

export const sign = (secret: string, body: string) =>
  Effect.gen(function* () {
    const mac = yield* Mac.Mac
    const tag = yield* mac.sign(yield* Mac.key(Mac.hmacSha256, new TextEncoder().encode(secret)), new TextEncoder().encode(body))
    return `sha256=${[...tag].map((b) => b.toString(16).padStart(2, "0")).join("")}`
  }).pipe(Effect.orDie)

const BASE_RUN = {
  detail: null,
  outcome: null,
  cost_usd: null,
  task_id: null,
  delivery_id: null,
  event: null,
  count: 1,
  batch_id: null,
  due_at: null,
  finished_at: null,
  agent_run_id: null,
  batch_key: null,
  payload: null,
}
export const newRun = (
  a: Pick<StoredAutomation, "id">,
  source: AutomationRun["source"],
  status: AutomationRun["status"],
  at: number,
  id: string,
): StoredRun => ({
  ...BASE_RUN,
  id,
  automation_id: a.id,
  source,
  status,
  created_at: Timestamp.make(isoOf(at)),
})

export const insertRun = (r: StoredRun) => Effect.flatMap(AutomationRepo, (repo) => repo.insertRun(r))
export const titles = (ts: ReadonlyArray<Task>) => ts.map((t) => t.title).toSorted()
