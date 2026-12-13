import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { tempDir, TestMcp, TestMcpOver } from "@huntaway/testing"
import { ApprovalRules } from "../../agents/ApprovalRules.ts"
import { Permissions } from "../../permissions/Permissions.ts"
import { Actor } from "../../platform/Changes.ts"
import { ProjectRepo } from "../../projects/ProjectRepo.ts"
import { Projects } from "../../projects/Projects.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { Tasks } from "../../tasks/Tasks.ts"
import { answer, answered, asked, forkAndAsk, input, pendingApprovals, settingsAnswered } from "./tests/approvals.ts"
import {
  agentOf,
  agentOn,
  at,
  boardSetup,
  bound,
  call,
  deep,
  eq,
  err,
  inc,
  nth,
  ok,
  pick,
  profile,
  project,
  setTask,
  settingsCall,
  task,
} from "./tests/board.ts"

const cutShort = (agent: Parameters<typeof forkAndAsk>[1], tool: string, args: unknown, id: string) =>
  forkAndAsk("huntaway", agent, tool, args, id).pipe(
    Effect.provide(TestMcpOver()),
    Effect.tap(() => Effect.flatMap(Permissions, (p) => p.notAsking(id))),
  )
const settingsCutShort = (agent: Parameters<typeof forkAndAsk>[1], tool: string, args: unknown, id: string) =>
  forkAndAsk("settings", agent, tool, args, id).pipe(
    Effect.provide(TestMcpOver()),
    Effect.tap(() => Effect.flatMap(Permissions, (p) => p.notAsking(id))),
  )
const exists = (id: string) =>
  Effect.map(
    Effect.flatMap(TaskRepo, (r) => r.get(id)),
    (t) => t !== null,
  )

type McpEnv = Layer.Success<ReturnType<typeof TestMcp>> | Scope.Scope
type BoardCtx = Effect.Success<ReturnType<typeof boardSetup>>
const tBoard = <E>(name: string, fn: (ctx: BoardCtx) => Effect.Effect<void, E, McpEnv>, key = "KIW", proj = "kiwicd") =>
  it.effect(name, () => Effect.flatMap(boardSetup(key, proj), fn).pipe(Effect.scoped, Effect.provide(TestMcp())))

describe("delete_task", () => {
  it.effect("deletes only on confirmation, survives restarts, and obeys board rules", () =>
    Effect.gen(function* () {
      const p = yield* profile("personal")
      const kiw = yield* project(p, "kiwicd", "KIW")
      const caller = yield* task(kiw, "Caller")
      yield* setTask(caller.id, { permission_mode: "bypassPermissions" })
      const me = yield* agentOn(caller)
      const [doomed, kept] = [yield* task(kiw, "Doomed"), yield* task(kiw, "Kept")]
      const m = bound(me)

      inc(yield* m.err("delete_task", { task_id: "KIW-1" }, "c0"), "can't delete your own task")
      eq(yield* pendingApprovals, 0)

      let { result, approval } = yield* answered(me, "delete_task", { task_id: "KIW-3", reason: "A duplicate of KIW-2" }, "c1", false)
      inc(err(result), "didn't approve deleting KIW-3, so nothing was deleted")
      deep([yield* exists(kept.id), approval.kind, approval.tool_name], [true, "delete_task", "delete_task"])
      deep(pick(input(approval), "delete.key", "delete.title", "task.key", "project.key", "reason", "delete_branch"), [
        "KIW-3",
        "Kept",
        "KIW-1",
        "KIW",
        "A duplicate of KIW-2",
        false,
      ])
      eq((yield* (yield* TaskRepo).get(caller.id))?.attention_reason, "Delete a task?")

      ;({ result } = yield* answered(me, "delete_task", { task_id: "KIW-2" }, "c2", true))
      deep([...pick(ok(result), "deleted", "key"), yield* exists(doomed.id), yield* exists(kept.id)], [true, "KIW-2", false, true])

      const running = yield* Effect.forkChild(call(me, "delete_task", { task_id: "KIW-3" }, "c3"))
      yield* asked("c3")
      yield* (yield* Tasks).delete(kept.id, { deleteBranch: false }, Actor.user)
      deep(ok(yield* Fiber.join(running)), { deleted: false, key: "KIW-3", note: "It was deleted meanwhile (not by this call)." })
      eq(yield* pendingApprovals, 0)

      const mine = yield* agentOf(p)
      inc(yield* m.err("delete_task", { task_id: "A-1" }, "c4"), "the profile's assistant can't be deleted")

      const [t4, t5] = [yield* task(kiw, "Doomed2"), yield* task(kiw, "Kept2")]
      yield* cutShort(me, "delete_task", { task_id: t4.key }, "r1")
      const retried = yield* answered(me, "delete_task", { task_id: t5.key }, "r1", true).pipe(Effect.provide(TestMcpOver()))
      deep([ok(retried.result)["key"], yield* exists(t4.id), yield* exists(t5.id)], [t4.key, false, true])

      const rules = yield* ApprovalRules
      yield* rules.set(p.id, { rules: [{ tool: "mcp__huntaway", decision: "ask" }] })
      const t6 = yield* task(kiw, "Ruled")
      const runRule = yield* Effect.forkChild(call(mine, "delete_task", { task_id: t6.id }, "d"))
      const a = yield* asked("d")
      deep([a.kind, at(input(a), "delete", "key")], ["delete_task", t6.key])
      deep(
        (yield* (yield* Permissions).pending({ task: mine.run.task_id })).map((r) => r.rule),
        ["mcp__huntaway"],
      )
      yield* answer(a.request_id, true)
      deep([ok(yield* Fiber.join(runRule))["deleted"], yield* exists(t6.id)], [true, false])
      const ruled = yield* (yield* SqlClient.SqlClient)<{ readonly n: number }>`SELECT COUNT(*) AS n FROM permission_requests WHERE rule IS NOT NULL`.pipe(
        Effect.orDie,
      )
      eq(ruled[0]?.n, 1, "delete_task was asked about twice")
      deep(
        (yield* rules.log({ profile_id: p.id })).map((l) => [l.tool_name, l.rule, l.outcome, l.answered_by]),
        [["mcp__huntaway__delete_task", "mcp__huntaway", "allowed", "user"]],
      )

      yield* rules.set(p.id, { rules: [{ tool: "mcp__huntaway__delete_task", decision: "never" }] })
      inc(err(yield* call(mine, "delete_task", { task_id: t5.id }, "d2")), "mcp__huntaway__delete_task")
      assert.isTrue(yield* exists(t5.id))
    }).pipe(Effect.provide(TestMcp())),
  )
})

describe("update_project", () => {
  tBoard(
    "changes prompts without asking, validates paths, and refuses regular tasks",
    Effect.fnUntraced(function* ({ proj: kiw, s }) {
      const worker = yield* agentOn(yield* task(kiw, "Caller"))
      inc(err(yield* call(worker, "update_project", { project_id: "KIW", merge_prompt: "x" })), "unknown tool update_project")
      inc(err(yield* settingsCall(worker, "update_project", { project_id: "KIW", merge_prompt: "x" })), "only available to the profile's assistant")

      const up = (args: Readonly<Record<string, unknown>>) => s.ok("update_project", { project_id: "KIW", ...args })
      const upErr = (args: Readonly<Record<string, unknown>>) => s.err("update_project", { project_id: "KIW", ...args })

      deep(pick(yield* up({ merge_prompt: "Squash-merge it.", review_rounds: 3 }), "merge_prompt", "start_prompt.default", "review_rounds"), [
        { instructions: "Squash-merge it.", default: false },
        true,
        3,
      ])
      deep(pick(yield* up({ merge_prompt: "", name: "Kiwi CD", model: "opus" }), "merge_prompt.default", "name", "model"), [true, "Kiwi CD", "opus"])
      assert.isNull((yield* up({ model: "" }))["model"])
      yield* s.call("update_project", { project_id: "KIW", setup_script: "", use_worktrees: true })
      eq(yield* pendingApprovals, 0)

      deep((yield* up({ reviewers: [{ model: " opus ", effort: "" }] }))["reviewers"], [{ claude_config_id: null, model: "opus", effort: null }])
      deep((yield* up({ reviewers: null }))["reviewers"], [])
      eq(at(nth((yield* up({ summarizer: { model: "sonnet" } }))["summarizers"]), "model"), "sonnet")
      deep(at(nth((yield* up({ summarizers: [{ name: "A" }, { name: "B", skills: ["tldr"] }] }))["summarizers"], 1), "skills"), ["tldr"])
      deep((yield* up({ summarizer: null }))["summarizers"], [])
      eq((yield* up({ group_name: "Kiwi" }))["group_name"], "Kiwi")
      assert.isNull((yield* up({ group_name: "" }))["group_name"])

      for (const [args, why] of [
        [{ name: " " }, "name can't be blank"],
        [{}, "nothing to change"],
        [{ reviewers: [{ claude_config_id: "nope" }] }, "nope"],
        [{ repo_path: "/nowhere" }, "/nowhere isn't a folder"],
        [{ repo_path: "/nowhere/deeper", move_repo: true }, "/nowhere/deeper's parent folder doesn't exist"],
        [{ move_repo: true }, "move_repo needs a new repo_path"],
        [{ repo_path: kiw.repo_path, move_repo: true }, "move_repo needs a new repo_path"],
        [{ status_scripts: { later: "x" } }, 'unknown status "later" in status_scripts'],
      ] as const)
        inc(yield* upErr(args), why)
      deep([yield* pendingApprovals, Option.getOrThrow(yield* (yield* ProjectRepo).get(kiw.id)).repo_path], [0, kiw.repo_path])
    }),
  )

  tBoard(
    "approves risky changes and worktree files; applies only diffs",
    Effect.fnUntraced(function* ({ proj: kiw, me }) {
      yield* setTask(me.run.task_id, { permission_mode: "bypassPermissions" })
      const projects = yield* Projects
      const change = { project_id: "KIW", permission_mode: "bypassPermissions", setup_script: "npm ci", base_branch: "develop", reason: "Faster setup" }

      const { result, approval } = yield* settingsAnswered(me, "update_project", change, false, "c1")
      inc(err(result), "didn't approve changing setup_script, permission_mode, so nothing was changed")
      let stored = yield* projects.get(kiw.id)
      deep([stored.permission_mode, stored.setup_script, stored.base_branch], [null, "", "main"])
      deep([approval.kind, approval.tool_name, approval.task_id], ["project", "update_project", me.run.task_id])
      const shown = input(approval)
      deep(pick(shown, "project.key", "task.key", "reason"), ["KIW", "A-1", "Faster setup"])
      const changes = at(shown, "changes")
      const field = (f: string) => (Array.isArray(changes) ? changes.find((c) => at(c, "field") === f) : undefined)
      deep(field("permission_mode"), { field: "permission_mode", from: null, to: "bypassPermissions", needs_approval: true })
      eq(at(field("base_branch"), "needs_approval"), false)

      const running = yield* Effect.forkChild(settingsCall(me, "update_project", change, "c2"))
      const a2 = yield* asked("c2")
      yield* setTask(me.run.task_id, { permission_mode: "dontAsk" })
      yield* (yield* Permissions).applyMode(me.run.task_id)
      yield* answer(a2.request_id, true)
      deep(pick(ok(yield* Fiber.join(running)), "permission_mode", "setup_script", "base_branch"), ["bypassPermissions", "npm ci", "develop"])
      deep((yield* (yield* TaskRepo).get(me.run.task_id))?.auto_allow, [])

      const running3 = yield* Effect.forkChild(
        settingsCall(me, "update_project", { project_id: "KIW", permission_mode: "bypassPermissions", setup_script: "npm install" }, "c5"),
      )
      const a3 = yield* asked("c5")
      yield* projects.update(kiw.id, { permission_mode: "default" })
      yield* answer(a3.request_id, true)
      const fields = at(input(a3), "changes")
      deep(Array.isArray(fields) ? fields.map((c) => at(c, "field")) : [], ["setup_script"])
      eq(ok(yield* Fiber.join(running3))["permission_mode"], "default")
      stored = yield* projects.get(kiw.id)
      deep([stored.permission_mode, stored.setup_script], ["default", "npm install"])

      const same = { project_id: "KIW", status_scripts: { done: "  " }, reviewers: [], use_worktrees: true, repo_path: kiw.repo_path }
      deep([...pick(ok(yield* settingsCall(me, "update_project", same, "c6")), "status_scripts", "reviewers"), yield* pendingApprovals], [{}, [], 0])

      const wf = { project_id: "KIW", copy_files: ".env", link_folders: "models" }
      const denied = yield* settingsAnswered(me, "update_project", wf, false, "f1")
      inc(err(denied.result), "didn't approve changing copy_files, link_folders")
      const wfFields = at(input(denied.approval), "changes")
      deep(Array.isArray(wfFields) ? wfFields.map((c) => at(c, "field")) : [], ["copy_files", "link_folders"])
      stored = yield* projects.get(kiw.id)
      deep([stored.copy_files, stored.link_folders], ["", ""])
      deep(pick(ok((yield* settingsAnswered(me, "update_project", wf, true, "f2")).result), "copy_files", "link_folders"), [".env", "models"])
      inc(err(yield* settingsCall(me, "update_project", { project_id: "KIW", link_folders: "../elsewhere" }, "f3")), "link_folders: ../elsewhere")
      eq(yield* pendingApprovals, 0)
    }),
  )

  tBoard(
    "retries across restarts apply only shown fields, and deleting the project expires approval",
    Effect.fnUntraced(function* ({ proj: kiw, me }) {
      const projects = yield* Projects
      const change = { project_id: "KIW", name: "kiwicd", setup_script: "npm ci" }
      yield* settingsCutShort(me, "update_project", change, "c1")
      yield* projects.update(kiw.id, { name: "Kiwi", setup_script: "npm ci" })
      const { result, approval } = yield* settingsAnswered(me, "update_project", change, true, "c1").pipe(Effect.provide(TestMcpOver()))
      const shown = at(input(approval), "changes")
      deep([ok(result)["name"], Array.isArray(shown) ? shown.length : 0, yield* pendingApprovals], ["Kiwi", 1, 0])

      for (const [id, allow, expected] of [
        ["c2", false, "didn't approve changing setup_script"],
        ["c3", true, "interrupted"],
      ] as const) {
        yield* answer(yield* settingsCutShort(me, "update_project", { project_id: "KIW", setup_script: "make" }, id), allow)
        if (!allow) yield* projects.update(kiw.id, { setup_script: "" })
        inc(
          yield* Effect.map(settingsCall(me, "update_project", { project_id: "KIW", setup_script: "make" }, id), err).pipe(Effect.provide(TestMcpOver())),
          expected,
        )
        eq((yield* projects.get(kiw.id)).setup_script, "")
      }
      inc(err(yield* settingsCall(me, "delete_project", { project_id: "KIW" }, "c4")), "delete_project")

      const running = yield* Effect.forkChild(settingsCall(me, "update_project", { project_id: "KIW", setup_script: "make" }, "c5"))
      yield* asked("c5")
      yield* projects.delete(kiw.id)
      inc(err(yield* Fiber.join(running)), "Request expired")
      eq(yield* pendingApprovals, 0)
    }),
  )
})

describe("create_project", () => {
  tBoard(
    "adds a folder only once the user approves it, where the user saw it; regular tasks are refused",
    Effect.fnUntraced(function* ({ p, proj: kiw, me }) {
      const fs = yield* FileSystem.FileSystem
      const worker = yield* agentOn(yield* task(kiw, "Caller"))
      inc(err(yield* call(worker, "create_project", { repo_path: "/tmp/nope" })), "unknown tool create_project")
      inc(err(yield* settingsCall(worker, "create_project", { repo_path: "/tmp/nope" })), "only available to the profile's assistant")
      yield* setTask(me.run.task_id, { permission_mode: "bypassPermissions" })
      const root = yield* fs.realPath(yield* tempDir).pipe(Effect.orDie)
      const home = `${root}/home`
      yield* fs.makeDirectory(home).pipe(Effect.orDie)
      const count = Effect.map(
        Effect.flatMap(ProjectRepo, (r) => r.list(p.id)),
        (all) => all.length,
      )

      const fresh = `${root}/new/site`
      const denied = yield* settingsAnswered(me, "create_project", { repo_path: fresh, name: "Site", reason: "The user asked for one" }, false, "c1")
      inc(err(denied.result), `didn't approve adding ${fresh} as a project, so nothing was added`)
      deep(
        [yield* count, yield* fs.exists(`${root}/new`).pipe(Effect.orDie), denied.approval.kind, denied.approval.tool_name],
        [1, false, "project", "create_project"],
      )
      const shown = input(denied.approval)
      deep(pick(shown, "op", "repo_path", "exists", "git"), ["create", fresh, false, false])
      deep(pick(shown, "project.name", "project.key", "board", "task.key", "reason", "permission_mode"), [
        "Site",
        "SIT",
        "personal",
        "A-1",
        "The user asked for one",
        "default",
      ])
      eq((yield* (yield* TaskRepo).get(me.run.task_id))?.attention_reason, "Add a project?")

      yield* fs.symlink(home, `${root}/link`).pipe(Effect.orDie)
      const approved = yield* settingsAnswered(me, "create_project", { repo_path: `${root}/link/../link` }, true, "c2")
      deep(pick(input(approved.approval), "repo_path", "exists", "project.name"), [home, true, "home"])
      deep([...pick(ok(approved.result), "repo_path", "name", "profile"), yield* count], [home, "home", "personal", 2])

      for (const bad of ["relative/path", "/nonexistent-ia/../x"]) {
        const e = err(yield* settingsCall(me, "create_project", { repo_path: bad }, `bad-${bad}`))
        assert.isTrue(e.includes("absolute path") || e.includes("can be created"), `${bad}: ${e}`)
      }
      inc(err(yield* settingsCall(me, "create_project", { repo_path: "" }, "c3")), "create_project needs repo_path")
      yield* fs.writeFileString(`${root}/file`, "").pipe(Effect.orDie)
      inc(err(yield* settingsCall(me, "create_project", { repo_path: `${root}/file` }, "c4")), "is not a directory")
      eq(yield* pendingApprovals, 0)

      const later = `${root}/later`
      yield* settingsCutShort(me, "create_project", { repo_path: later }, "m1")
      const retried = yield* settingsAnswered(me, "create_project", { repo_path: later }, true, "m1").pipe(Effect.provide(TestMcpOver()))
      deep([ok(retried.result)["repo_path"], yield* count, (yield* fs.stat(later).pipe(Effect.orDie)).type], [later, 3, "Directory"])
    }),
  )
})
