import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import type { ProjectId } from "@huntaway/contracts"
import { TestMcp, TestMcpOver } from "@huntaway/testing"
import { AutomationRepo } from "../../automations/AutomationRepo.ts"
import { Automations } from "../../automations/Automations.ts"
import { hookPath } from "../../automations/model.ts"
import { Permissions } from "../../permissions/Permissions.ts"
import { HostSettings } from "../../settings/HostSettings.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { answer, answered, asked, forkAndAsk, input, pendingApprovals } from "./tests/approvals.ts"
import { agentOf, agentOn, at, boardSetup, bound, call, deep, eq, err, grant, inc, nth, ok, pick, profile, project, setTask, task } from "./tests/board.ts"

const cutShort = (agent: Parameters<typeof forkAndAsk>[1], tool: string, args: unknown, id: string) =>
  forkAndAsk("huntaway", agent, tool, args, id).pipe(Effect.provide(TestMcpOver()))
const automationsOf = (projectId: ProjectId) => Effect.flatMap(AutomationRepo, (r) => r.list(projectId))
type McpEnv = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
type BoardCtx = Effect.Success<ReturnType<typeof boardSetup>>
const tBoard = <E>(name: string, fn: (ctx: BoardCtx) => Effect.Effect<void, E, McpEnv>) =>
  it.effect(name, () => Effect.flatMap(boardSetup(), fn).pipe(Effect.scoped, Effect.provide(TestMcp())))

const wh = (name: string) => ({
  project_id: "KIW",
  name,
  trigger: { kind: "webhook", filters: [{ path: "event", op: "equals", value: "issues" }] },
  action: { kind: "create_task", title: "Triage: {{body.issue.title}}", description: "Look at {{body.issue.html_url}}", start: true },
  generate_secret: true,
  reason: "Triage new issues",
})
const nudgeKiw = (taskRef: string) => ({
  project_id: "KIW",
  name: "Nudge",
  trigger: { kind: "daily", time: "9:00", weekdays: ["fri", "mon"] },
  action: { kind: "send_to_task", task_id: taskRef, message: "Anything new?" },
})

describe("automation tools", () => {
  tBoard(
    "the assistant creates automations only once the user approves; regular tasks are refused",
    Effect.fnUntraced(function* ({ p, proj: kiw, me, m }) {
      const oth = yield* project(p, "other", "OTH")
      const caller = yield* task(kiw, "Caller")
      const worker = bound(yield* agentOn(caller))
      yield* setTask(me.run.task_id, { permission_mode: "bypassPermissions" })
      const elsewhere = yield* task(oth, "Elsewhere")

      for (const [tool, args] of [
        ["list_automations", { project_id: "KIW" }],
        ["create_automation", wh("Triage")],
      ] as const) {
        inc(yield* worker.err(tool, args), "only available to the profile's assistant")
      }
      eq(yield* pendingApprovals, 0)

      let { result, approval } = yield* answered(me, "create_automation", wh("Triage"), "c1", false)
      inc(err(result), `didn't approve creating the automation "Triage", so nothing was created`)
      assert.lengthOf(yield* automationsOf(kiw.id), 0)
      deep([approval.kind, approval.tool_name], ["automation", "create_automation"])
      const shown = input(approval)
      deep(pick(shown, "op", "project.key", "task.key", "reason"), ["create", "KIW", "A-1", "Triage new issues"])
      deep(pick(shown, "automation.name", "automation.enabled", "automation.signed", "automation.trigger.kind"), ["Triage", true, true, "webhook"])
      deep(pick(shown, "automation.action.title", "automation.action.start", "automation.action.status"), ["Triage: {{body.issue.title}}", true, "todo"])
      eq((yield* (yield* TaskRepo).get(me.run.task_id))?.attention_reason, "Approve an automation?")

      ;({ result } = yield* answered(me, "create_automation", wh("Triage"), "c2", true))
      const made = ok(result)
      const [stored] = yield* automationsOf(kiw.id)
      deep([made["approval_note"], stored?.name, stored?.enabled, stored?.secret], [undefined, "Triage", true, made["secret"]])
      assert.isTrue(typeof made["secret"] === "string" && made["secret"].length > 20)
      eq(made["hook_path"], stored === undefined ? "" : hookPath(stored))
      assert.isString(made["webhook_note"])

      yield* (yield* HostSettings).update({ public_url: "https://board.example.com" }).pipe(Effect.orDie)
      const firstAuto = nth((yield* m.ok("list_automations", { project_id: "KIW" }, "c3"))["automations"])
      deep(pick(firstAuto, "webhook_url", "secret"), [`https://board.example.com${stored === undefined ? "" : hookPath(stored)}`, undefined])

      for (const [id, args, why] of [
        ["c4", nudgeKiw(elsewhere.key), "only send messages to tasks in its own project"],
        ["c5", nudgeKiw("KIW-99"), "not found"],
        ["c6", { ...nudgeKiw("KIW-1"), trigger: { kind: "interval", every_minutes: 1 } }, "every_minutes"],
        ["c7", { ...nudgeKiw("KIW-1"), generate_secret: true }, "only a webhook"],
      ] as const)
        inc(yield* m.err("create_automation", args, id), why)
      eq(yield* pendingApprovals, 0)

      ;({ approval } = yield* answered(me, "create_automation", nudgeKiw("KIW-1"), "c8", true))
      deep(pick(at(input(approval), "automation"), "target.key", "target.title", "trigger", "action.task_id"), [
        "KIW-1",
        "Caller",
        { kind: "daily", time: "09:00", weekdays: ["mon", "fri"] },
        caller.id,
      ])
      assert.lengthOf(yield* automationsOf(kiw.id), 2)
    }),
  )

  tBoard(
    "the assistant changes, runs and deletes automations",
    Effect.fnUntraced(function* ({ proj: kiw, me, m }) {
      const automations = yield* Automations
      const body = {
        name: "Weekly",
        trigger: { kind: "interval" as const, every_minutes: 60 },
        action: { kind: "create_task" as const, title: "Update deps {{date}}" },
      }
      const a = yield* automations.create({ _tag: "Project", id: kiw.id }, body)
      const get = Effect.map(
        Effect.flatMap(AutomationRepo, (r) => r.get(a.id)),
        (x) => x ?? assert.fail("gone"),
      )

      deep(
        [
          ...pick(
            yield* m.ok("update_automation", { project_id: "KIW", automation_id: "weekly", enabled: false, name: "Weekly deps" }, "c1"),
            "enabled",
            "name",
          ),
          yield* pendingApprovals,
        ],
        [false, "Weekly deps", 0],
      )
      inc(yield* m.err("update_automation", { automation_id: a.id, enabled: false }, "c2"), "nothing to change")

      let { result, approval } = yield* answered(me, "update_automation", { automation_id: a.id, enabled: true }, "c3", false)
      inc(err(result), `didn't approve changing the automation "Weekly deps"`)
      deep([(yield* get).enabled, at(input(approval), "changes")], [false, ["enabled"]])

      const running = yield* Effect.forkChild(
        call(
          me,
          "update_automation",
          { automation_id: a.id, name: "Weekly deps", action: { kind: "create_task", title: "Bump deps", status: "backlog" } },
          "c4",
        ),
      )
      approval = yield* asked("c4")
      yield* automations.update(a.id, { name: "Deps" })
      yield* answer(approval.request_id, true)
      ok(yield* Fiber.join(running))
      deep(pick(input(approval), "op", "changes", "before.action.title", "automation.action.title", "automation.action.status"), [
        "update",
        ["action"],
        "Update deps {{date}}",
        "Bump deps",
        "backlog",
      ])
      const now = yield* get
      eq(now.name, "Deps")
      assert.isTrue(now.action.kind === "create_task" && now.action.title === "Bump deps" && now.action.status === "backlog")

      const ran = yield* m.ok("run_automation", { project_id: "KIW", automation_id: "Deps" }, "c5")
      eq(ran["status"], "ok", String(ran["detail"]))
      eq((yield* (yield* TaskRepo).get(String(ran["task_id"])))?.title, "Bump deps")

      const changing = yield* Effect.forkChild(call(me, "update_automation", { automation_id: a.id, trigger: { kind: "interval", every_minutes: 30 } }, "c6"))
      yield* asked("c6")
      yield* automations.delete(a.id)
      inc(err(yield* Fiber.join(changing)), "was deleted meanwhile")
      eq(yield* pendingApprovals, 0)

      const b = yield* automations.create({ _tag: "Project", id: kiw.id }, body)
      ;({ result, approval } = yield* answered(me, "delete_automation", { automation_id: b.id, reason: "Not needed" }, "c7", false))
      inc(err(result), `didn't approve deleting the automation "Weekly"`)
      deep(pick(input(approval), "op", "reason"), ["delete", "Not needed"])
      assert.lengthOf(yield* automationsOf(kiw.id), 1)
      eq((yield* (yield* TaskRepo).get(me.run.task_id))?.attention_reason, "Delete an automation?")
      ;({ result } = yield* answered(me, "delete_automation", { project_id: "KIW", automation_id: "Weekly" }, "c8", true))
      eq(ok(result)["deleted"], true)
      assert.lengthOf(yield* automationsOf(kiw.id), 0)
    }),
  )

  tBoard(
    "the user picks an automation's model and effort as they approve it",
    Effect.fnUntraced(function* ({ proj: kiw, me }) {
      const caller = yield* task(kiw, "Caller")
      const args = {
        project_id: "KIW",
        name: "Release",
        trigger: { kind: "interval", every_minutes: 60 },
        action: { kind: "create_task", title: "Release", effort: "low" },
      }

      const made = ok((yield* answered(me, "create_automation", args, "c1", true, { automation: { model: " opus " } })).result)
      deep(pick(made, "action.model", "action.effort"), ["opus", "low"])
      inc(String(made["approval_note"]), "model opus, effort low")
      const id = String(made["id"])

      const { approval } = yield* answered(me, "update_automation", { automation_id: id, trigger: { kind: "interval", every_minutes: 30 } }, "c2", true, {
        automation: { model: null, effort: "high" },
      })
      const b = (yield* (yield* AutomationRepo).get(id)) ?? assert.fail("gone")
      assert.isTrue(b.trigger.kind === "interval" && b.trigger.every_minutes === 30)
      assert.isTrue(b.action.kind === "create_task" && b.action.model === null && b.action.effort === "high" && b.action.title === "Release")
      const rows = yield* (yield* SqlClient.SqlClient)<{
        readonly input: string
      }>`SELECT input FROM permission_requests WHERE id = ${approval.request_id}`.pipe(Effect.orDie)
      inc(rows[0]?.input ?? "", `"changes":["action","trigger"]`)

      const rejectAnswer = (tool: string, callArgs: unknown, callId: string, automation: { model?: string; effort?: string }, why: string) =>
        Effect.gen(function* () {
          const pending = yield* Effect.forkChild(call(me, tool, callArgs, callId))
          const q = yield* asked(callId)
          const refused = yield* Effect.flip(Effect.flatMap(Permissions, (perm) => perm.answer(q.request_id, { decision: "allow", automation }, "user")))
          inc(String(at(refused, "reason")), why)
          yield* answer(q.request_id, false)
          err(yield* Fiber.join(pending))
        })

      yield* rejectAnswer(
        "update_automation",
        { automation_id: id, trigger: { kind: "interval", every_minutes: 45 } },
        "c3",
        { effort: "turbo" },
        "effort must be one of",
      )
      yield* rejectAnswer(
        "create_automation",
        {
          project_id: "KIW",
          name: "Nudge",
          trigger: { kind: "interval", every_minutes: 60 },
          action: { kind: "send_to_task", task_id: caller.key, message: "Hi" },
        },
        "c4",
        { model: "opus" },
        "only for approving an automation that creates tasks",
      )
    }),
  )

  tBoard(
    "cross-board access is enforced and restart retries keep pending approvals",
    Effect.fnUntraced(function* ({ proj: kiw, me, m }) {
      const work = yield* profile("work")
      const sec = yield* project(work, "secret", "SEC")
      const body = { name: "Nightly", trigger: { kind: "daily" as const, time: "02:00" }, action: { kind: "create_task" as const, title: "Nightly" } }
      const theirs = yield* (yield* Automations).create({ _tag: "Project", id: sec.id }, body)

      for (const [tool, args] of [
        ["list_automations", { project_id: "SEC" }],
        ["list_automations", { project_id: "work:SEC" }],
        ["create_automation", { project_id: "SEC", name: "x", trigger: body.trigger, action: body.action }],
        ["update_automation", { automation_id: theirs.id, enabled: false }],
        ["delete_automation", { automation_id: theirs.id }],
        ["run_automation", { automation_id: theirs.id }],
      ] as const)
        eq((yield* call(me, tool, args))._tag, "Err", tool)
      assert.isTrue((yield* (yield* AutomationRepo).get(theirs.id))?.enabled)
      assert.lengthOf(yield* (yield* AutomationRepo).runs(theirs.id, 10), 0)
      eq(yield* pendingApprovals, 0)

      const hidden = yield* task(sec, "Hidden")
      const msg = { project_id: "KIW", name: "x", trigger: body.trigger, action: { kind: "send_to_task", task_id: hidden.id, message: "hi" } }
      inc(yield* m.err("create_automation", msg), `task ${hidden.id} not found in KIW`)
      yield* grant(work, ["personal"])
      eq(at(nth((yield* m.ok("list_automations", { project_id: "SEC" }))["automations"]), "id"), theirs.id)
      inc(yield* m.err("create_automation", msg), "its own project")

      const asks = Effect.map(
        Effect.flatMap(SqlClient.SqlClient, (sql) =>
          sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM permission_requests WHERE kind = 'automation'`.pipe(Effect.orDie),
        ),
        (rows) => rows[0]?.n ?? 0,
      )
      yield* cutShort(me, "create_automation", wh("Triage"), "r1")
      const { result } = yield* answered(me, "create_automation", wh("Other"), "r1", true).pipe(Effect.provide(TestMcpOver()))
      deep([ok(result)["name"], yield* asks, (yield* automationsOf(kiw.id)).length], ["Triage", 1, 1])
      for (const [id, name, allow, why] of [
        ["r2", "Second", false, "didn't approve"],
        ["r3", "Third", true, "interrupted"],
      ] as const) {
        yield* answer(yield* cutShort(me, "create_automation", wh(name), id), allow)
        inc(err(yield* call(me, "create_automation", wh(name), id).pipe(Effect.provide(TestMcpOver()))), why)
        assert.lengthOf(yield* automationsOf(kiw.id), 1)
      }
      eq(yield* asks, 3)
    }),
  )

  tBoard(
    "the assistant sets up routines once the user approves",
    Effect.fnUntraced(function* ({ p, proj: kiw, me: mine, m }) {
      const remind = {
        name: "Call Sam",
        trigger: { kind: "at", at: "2030-01-01T09:00:00Z" },
        action: { kind: "message_assistant", mode: "thread", message: "Remind the user to call Sam." },
        reason: "The user asked to be reminded",
      }
      const { result, approval } = yield* answered(mine, "create_automation", remind, "c1", true)
      const made = ok(result)
      deep(pick(input(approval), "profile.id", "automation.action.kind"), [p.id, "message_assistant"])
      deep([at(input(approval), "project") ?? null, ...pick(made, "profile_id", "project_id")], [null, p.id, null])
      eq(at(nth((yield* m.ok("list_automations", {}, "c2"))["routines"]), "name"), "Call Sam")
      const worker = bound(yield* agentOn(yield* task(kiw, "Worker")))
      inc(yield* worker.err("list_automations", {}, "c3"), "only available to the profile's assistant")
      inc(yield* worker.err("list_automations", { routines: true }, "c3b"), "only available to the profile's assistant")

      const changed = yield* answered(mine, "update_automation", { automation_id: "call sam", precheck: "test -f flag", budget_usd: 0.5 }, "c4", true)
      deep([ok(changed.result)["precheck"], at(input(changed.approval), "changes")], ["test -f flag", ["budget_usd", "precheck"]])
      inc(
        yield* m.err(
          "create_automation",
          { name: "x", routines: true, trigger: { kind: "interval", every_minutes: 60 }, action: { kind: "create_task", title: "x" } },
          "c5",
        ),
        "only message the assistant",
      )

      const work = yield* profile("work")
      yield* grant(p, ["work"])
      const theirs = bound(yield* agentOf(work))
      const id = String(made["id"])
      eq(yield* theirs.err("run_automation", { automation_id: id }), `not found: automation ${id}`)
      inc(yield* theirs.err("list_automations", { routines: true, profile: "personal" }), "its own profile")
    }),
  )
})
