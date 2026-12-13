import { existsSync, mkdirSync, symlinkSync } from "node:fs"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Option, Result, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SqlClient } from "effect/sql"
import { TestClock } from "effect/testing"
import { ProfileId, RequestId, TaskId, threadKindOf, Timestamp } from "@huntaway/contracts"
import type { PermissionAnswer, PermissionMode } from "@huntaway/contracts"
import { blockedReason } from "@huntaway/shared"
import type { Decision as RuleDecision } from "@huntaway/shared"
import { fakeAgent, TestBoard } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { DataDir } from "../platform/DataDir.ts"
import { AgentRequests } from "../runs/AgentRequests.ts"
import { RunOutput } from "../runs/RunOutput.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Threads } from "../threads/Threads.ts"
import { ThreadStore } from "../threads/ThreadStore.ts"
import { PermissionRepo } from "./PermissionRepo.ts"
import { DONT_ASK_DENIAL, EXPIRED, EXPIRED_UNANSWERED, Permissions, promptCallId, SKIPPED } from "./Permissions.ts"
import type { Decision } from "./Permissions.ts"
import { reason } from "./prompts.ts"
import { UserMessages } from "./UserMessages.ts"

type Env = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
const test = (name: string, f: () => Generator<Effect.Effect<unknown, object | string, Env>, void, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped, Effect.provide(TestBoard())))
const [AT, Json, P] = [Timestamp.make("2026-11-12T00:00:00.000Z"), Schema.fromJsonString(Schema.Unknown), ProfileId.make("p")]
const eq = <T>(a: T, b: T, m?: string) => assert.deepStrictEqual(a, b, m)
const is = <T>(a: T, b: T, m?: string) => assert.strictEqual(a, b, m)

const runningTask = (mode: PermissionMode | null = null, taskType: string | null = null) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ${AT})`.pipe(Effect.orDie)
    const n = yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks`.pipe(
      Effect.map((r) => r[0]?.n ?? 0),
      Effect.orDie,
    )
    const id = TaskId.make(`t-${n}`)
    yield* sql`INSERT INTO tasks (id, profile_id, number, title, status, running, permission_mode, task_type, last_activity_at, created_at, updated_at) VALUES (${id}, ${P}, ${n + 1}, 'A task', 'in_progress', 1, ${mode}, ${taskType}, ${AT}, ${AT}, ${AT})`.pipe(
      Effect.orDie,
    )
    return { task: id, agent: yield* fakeAgent({ task: id }) }
  })

const setMode = (task: TaskId, mode: PermissionMode | null) => Effect.flatMap(TaskRepo, (r) => r.write(task, { permission_mode: mode }, AT))
const taskRow = (id: TaskId) => Effect.flatMap(TaskRepo, (r) => r.get(id)).pipe(Effect.map((t) => t ?? assert.fail(`task ${id} is gone`)))
const ended = (task: TaskId, agent: FakeAgent) =>
  Effect.flatMap(RunRepo, (r) => r.end(agent.run.id, AT)).pipe(Effect.andThen(Effect.flatMap(TaskRepo, (r) => r.write(task, { running: false }, AT))))
const asked = (agent: FakeAgent, call: string, tool: string, input: unknown) =>
  Effect.gen(function* () {
    const permissions = yield* Permissions
    const told = yield* Effect.forkChild(permissions.ask({ run: agent.run, call_id: call }, { tool_name: tool, input, tool_use_id: null }))
    const id = yield* Effect.raceFirst(
      permissions.asking(call),
      Effect.flatMap(Fiber.join(told), (d) => Effect.die(`decided without asking ${call}: ${d.behavior}`)),
    )
    return { id, told }
  })
const decided = (agent: FakeAgent, call: string, tool: string, input: unknown = {}) =>
  Effect.flatMap(Permissions, (p) => p.ask({ run: agent.run, call_id: call }, { tool_name: tool, input, tool_use_id: null }))
const allowedFile = (agent: FakeAgent, call: string, tool: string, file_path: string) =>
  Effect.map(decided(agent, call, tool, { file_path }), (r) => r.behavior === "allow")
const answer = (id: RequestId, a: PermissionAnswer, by: Parameters<Permissions["Service"]["answer"]>[2] = "user") =>
  Effect.flatMap(Permissions, (p) => p.answer(id, a, by))
const expectTag = <A, E extends { readonly _tag: string }, R>(effect: Effect.Effect<A, E, R>, want: string) =>
  Effect.map(Effect.flip(effect), (e) => is(e._tag, want))
const row = (id: RequestId) =>
  Effect.flatMap(PermissionRepo, (r) => r.get(id)).pipe(Effect.map((r) => (Option.isSome(r) ? r.value : assert.fail(`no prompt ${id}`))))
const card = (task: TaskId, id: RequestId) => Effect.flatMap(ThreadStore, (s) => s.request(task, id)).pipe(Effect.map((r) => r?.request.metadata ?? {}))
const userMsgs = (task: TaskId) =>
  Effect.flatMap(Threads, (t) => t.stored(task)).pipe(Effect.map((s) => s.entries.flatMap((e) => (e.item.type === "user_message" ? [e.item.text] : []))))
const expireTask = (task: TaskId) => Effect.flatMap(Permissions, (p) => p.expireFor({ _tag: "Task", task }))
const skipFor = (task: TaskId) => Effect.flatMap(Permissions, (p) => p.skipFor(task))
const pending = (q: Parameters<Permissions["Service"]["pending"]>[0] = {}) => Effect.flatMap(Permissions, (p) => p.pending(q))
const deny = (message: string): Decision => ({ behavior: "deny", message })
const twoQuestions = {
  questions: [
    { question: "Which season?", header: "Season", multiSelect: false, options: [{ label: "Summer", description: "Warm" }, { label: "Winter" }] },
    { question: "Which pets?", header: "Pets", multiSelect: true, options: [{ label: "Cats" }, { label: "Dogs" }, { label: "Birds" }] },
  ],
}

describe("Permissions", () => {
  test("answers to Claude's questions go back as its tool takes them", function* () {
    const { task, agent } = yield* runningTask()
    const { id, told } = yield* asked(agent, "c1", "AskUserQuestion", twoQuestions)
    let t = yield* taskRow(task)
    eq([t.status, t.attention_reason], ["needs_attention", "Which season? (and 1 more question)"])
    yield* expectTag(answer(id, { decision: "allow", answers: [["Summer"]] }), "Invalid")
    yield* expectTag(answer(id, { decision: "allow", answers: [["Summer", "Winter"], []] }), "Invalid")
    is(yield* answer(id, { decision: "allow", answers: [[" Summer "], ["Cats", "Birds", "a lizard"]] }), "allowed")
    eq(yield* Fiber.join(told), {
      behavior: "allow",
      updatedInput: { ...twoQuestions, answers: { "Which season?": "Summer", "Which pets?": "Cats, Birds, a lizard" } },
    })
    const shown = yield* card(task, id)
    t = yield* taskRow(task)
    eq([shown["status"], shown["answers"]], ["allowed", [["Summer"], ["Cats", "Birds", "a lizard"]]])
    eq([t.status, t.attention_reason, t.auto_allow], ["in_progress", null, []])
  })

  test("questions are asked whatever the thread's mode, unless it asks nothing", function* () {
    const { task, agent } = yield* runningTask("bypassPermissions")
    is((yield* decided(agent, "b", "Bash", { command: "ls" })).behavior, "allow")
    const question = yield* asked(agent, "q", "AskUserQuestion", twoQuestions)
    yield* setMode(task, "default")
    const bash = yield* asked(agent, "b2", "Bash", {})
    yield* setMode(task, "bypassPermissions")
    const permissions = yield* Permissions
    yield* permissions.applyMode(task)
    eq([(yield* Fiber.join(bash.told)).behavior, (yield* row(bash.id)).status, (yield* row(question.id)).status], ["allow", "allowed", "pending"])
    yield* setMode(task, "dontAsk")
    yield* permissions.applyMode(task)
    eq(yield* Fiber.join(question.told), deny(DONT_ASK_DENIAL))
    is((yield* decided(agent, "q2", "AskUserQuestion", twoQuestions)).behavior, "deny")
  })

  test("only the first answer counts: two at once, one wins", function* () {
    const { task, agent } = yield* runningTask()
    const { id, told } = yield* asked(agent, "c1", "AskUserQuestion", twoQuestions)
    const pair = [
      Effect.result(answer(id, { decision: "allow", answers: [["Summer"], []] })),
      Effect.result(answer(id, { decision: "allow", answers: [["Winter"], []] })),
    ] as const
    const [a, b] = yield* Effect.all(pair, { concurrency: 2 })
    is([a, b].filter(Result.isSuccess).length, 1)
    const loser = Result.isFailure(a) ? a : b
    is(Result.isFailure(loser) ? loser.failure._tag : null, "PromptNotPending")
    const given = yield* Fiber.join(told)
    const season =
      given.behavior === "allow" && typeof given.updatedInput === "object" && given.updatedInput !== null
        ? Reflect.get(Reflect.get(given.updatedInput, "answers"), "Which season?")
        : null
    eq((yield* card(task, id))["answers"], [[season], []])
    yield* expectTag(answer(id, { decision: "deny" }), "PromptNotPending")
  })

  test("an answer that comes as the waiter registers, before it reads the row, is taken", function* () {
    const { agent } = yield* runningTask()
    const permissions = yield* Permissions
    const told = yield* Effect.forkChild(permissions.ask({ run: agent.run, call_id: "c1" }, { tool_name: "Bash", input: { command: "ls" }, tool_use_id: null }))
    yield* answer(yield* permissions.asking("c1"), { decision: "allow" })
    const allow = { behavior: "allow", updatedInput: { command: "ls" } }
    eq([yield* Fiber.join(told), yield* decided(agent, "c1", "Bash", { command: "ls" })], [allow, allow])
  })

  test("an approved plan carries on in the mode picked", function* () {
    const { task, agent } = yield* runningTask("plan")
    const plan = { plan: "# Plan: add a cache\n\n1. Do it", planFilePath: "/p.md" }
    let p = yield* asked(agent, "p1", "ExitPlanMode", plan)
    is((yield* taskRow(task)).attention_reason, "Plan ready for approval: add a cache")
    is(yield* answer(p.id, { decision: "deny", feedback: " Add tests too. " }), "denied")
    const denied = yield* Fiber.join(p.told)
    assert.isTrue(denied.behavior === "deny" && denied.message.endsWith("Their feedback:\n\nAdd tests too."))
    eq([(yield* card(task, p.id))["feedback"], (yield* taskRow(task)).permission_mode], ["Add tests too.", "plan"])
    p = yield* asked(agent, "p2", "ExitPlanMode", plan)
    yield* expectTag(answer(p.id, { decision: "allow", mode: "plan" }), "Invalid")
    yield* answer(p.id, { decision: "allow", mode: "acceptEdits" })
    eq(yield* Fiber.join(p.told), {
      behavior: "allow",
      updatedInput: plan,
      updatedPermissions: [{ type: "setMode", mode: "acceptEdits", destination: "session" }],
    })
    eq([(yield* taskRow(task)).permission_mode, (yield* card(task, p.id))["mode"]], ["acceptEdits", "acceptEdits"])
    for (const [c, a, want] of [
      ["p3", { decision: "allow" as const, mode: "default" as const }, { behavior: "allow", updatedInput: plan }],
      ["p4", { decision: "allow" as const }, null],
    ] as const) {
      yield* setMode(task, "plan")
      p = yield* asked(agent, c, "ExitPlanMode", plan)
      yield* answer(p.id, a)
      const d = yield* Fiber.join(p.told)
      if (want === null) is(d.behavior, "allow")
      else eq(d, want)
      is((yield* taskRow(task)).permission_mode, null)
    }
  })

  test("approving a plan in the thread's own mode keeps it", function* () {
    const { task, agent } = yield* runningTask("acceptEdits")
    const plan = { plan: "Do it" }
    const p1 = yield* asked(agent, "p1", "ExitPlanMode", plan)
    yield* answer(p1.id, { decision: "allow", mode: "acceptEdits" })
    const told = yield* Fiber.join(p1.told)
    eq(told.behavior === "allow" ? told.updatedPermissions : null, [{ type: "setMode", mode: "acceptEdits", destination: "session" }])
    is((yield* taskRow(task)).permission_mode, "acceptEdits")
    for (const [c, a, want, before] of [
      ["p2", { decision: "allow" as const }, "acceptEdits", null],
      ["p3", { decision: "allow" as const, mode: "default" as const }, null, null],
      ["p4", { decision: "allow" as const, mode: "default" as const }, "default", "default" as const],
    ] as const) {
      if (before !== null) yield* setMode(task, before)
      const p = yield* asked(agent, c, "ExitPlanMode", plan)
      yield* answer(p.id, a)
      is((yield* taskRow(task)).permission_mode, want)
    }
  })

  test("a question or plan whose run ended is answered by message; a tool call isn't", function* () {
    const { task, agent } = yield* runningTask()
    const [question, bash, plan] = [
      yield* asked(agent, "c1", "AskUserQuestion", twoQuestions),
      yield* asked(agent, "c2", "Bash", { command: "ls" }),
      yield* asked(agent, "c3", "ExitPlanMode", { plan: "Do it" }),
    ]
    yield* ended(task, agent)
    yield* expireTask(task)
    eq(yield* Fiber.join(question.told), deny(EXPIRED))
    yield* expectTag(answer(bash.id, { decision: "allow" }), "PromptNotPending")
    is(yield* answer(question.id, { decision: "allow", answers: [["Winter"], ["Dogs"]] }), "allowed")
    eq(yield* userMsgs(task), ["My answers to the questions you asked:\n\n- Which season?\n  Winter\n- Which pets?\n  Dogs"])
    const shown = yield* card(task, question.id)
    eq([shown["status"], shown["late"], shown["answers"]], ["allowed", true, [["Winter"], ["Dogs"]]])
    yield* expectTag(answer(question.id, { decision: "allow", answers: [["Summer"], []] }), "PromptNotPending")
    yield* expectTag(answer(plan.id, { decision: "allow", mode: "acceptEdits" }), "PromptMovedOn")
    is((yield* row(plan.id)).status, "expired")
  })

  test("a late plan's approval leaves plan mode before its message is sent", function* () {
    const { task, agent } = yield* runningTask("plan")
    const plan = yield* asked(agent, "p1", "ExitPlanMode", { plan: "Do it" })
    yield* ended(task, agent)
    yield* expireTask(task)
    yield* answer(plan.id, { decision: "allow", mode: "acceptEdits" })
    eq([(yield* taskRow(task)).permission_mode, yield* userMsgs(task)], ["acceptEdits", ["Your plan is approved: go ahead and implement it."]])
    is((yield* card(task, plan.id))["status"], "allowed")
  })

  it("says what a question or plan waits for", () => {
    const cases: ReadonlyArray<readonly [string, unknown, string]> = [
      ["AskUserQuestion", { questions: [{ question: "Which\n  one?" }] }, "Which one?"],
      ["request_user_input", { questions: [{ question: "A?" }, { question: "B?" }, { question: "C?" }] }, "A? (and 2 more questions)"],
      ["AskUserQuestion", {}, "The agent has questions for you"],
      ["ExitPlanMode", { plan: "\n## Plan: Add a cache\nSteps" }, "Plan ready for approval: Add a cache"],
      ["ExitPlanMode", { plan: "Just do it" }, "Plan ready for approval"],
      ["Bash", {}, "Approve Bash?"],
    ]
    for (const [tool, input, want] of cases) is(reason(tool, input), want)
  })

  test("lists pending prompts, all or a task's", function* () {
    const [a, b] = [yield* runningTask(), yield* runningTask()]
    const [first, second, third] = [
      yield* asked(a.agent, "r1", "Bash", { command: "ls" }),
      yield* asked(b.agent, "r2", "Bash", {}),
      yield* asked(a.agent, "r3", "Bash", {}),
    ]
    yield* answer(third.id, { decision: "allow" })
    eq(
      (yield* pending()).map((p) => p.id),
      [first.id, second.id],
    )
    const [onlyA] = yield* pending({ task: a.task })
    eq([onlyA?.id, onlyA?.task_id, onlyA?.input, (yield* pending({ profile: P })).length], [first.id, a.task, { command: "ls" }, 2])
  })

  test("always allows the tool from then on", function* () {
    const { task, agent } = yield* runningTask()
    const p = yield* asked(agent, "c1", "Bash", { command: "make" })
    yield* answer(p.id, { decision: "allow_always" })
    eq([(yield* Fiber.join(p.told)).behavior, (yield* taskRow(task)).auto_allow], ["allow", ["Bash"]])
    eq(yield* decided(agent, "c2", "Bash", { command: "ls" }), { behavior: "allow", updatedInput: { command: "ls" } })
  })
})

describe("Permissions: the thread's own documents folder (6.2)", () => {
  test("a labelled task's agent writes its own folder without asking, but not through a link out of it", function* () {
    const { task, agent } = yield* runningTask("default")
    yield* (yield* TaskRepo).write(task, { labels: ["plan"], group_name: "Shop" }, AT)
    const dataDir = yield* DataDir
    const d = dataDir.documents(task)
    assert.isTrue(yield* allowedFile(agent, "c1", "Write", `${d}/plan.html`))
    assert.isTrue(yield* allowedFile(agent, "c2", "Edit", `${d}/notes/a.md`))
    for (const [c, tool, file] of [
      ["c3", "Bash", `${d}/plan.html`],
      ["c4", "Write", `${d}/../other/plan.html`],
      ["c5", "Write", `${dataDir.root}/x.html`],
      ["c6", "Write", "plan.html"],
    ] as const) {
      yield* asked(agent, c, tool, { file_path: file })
    }
    const outside = `${dataDir.root}/elsewhere`
    for (const dir of [d, outside]) mkdirSync(dir, { recursive: true })
    for (const [src, dst] of [
      [outside, `${d}/out`],
      [`${outside}/missing.html`, `${d}/link.html`],
      [`${outside}/gone/x`, `${d}/deep`],
    ] as const)
      symlinkSync(src, dst)
    for (const [c, file] of [
      ["c7", `${d}/out/x.html`],
      ["c8", `${d}/link.html`],
      ["c9", `${d}/deep/y.html`],
    ] as const)
      yield* asked(agent, c, "Write", { file_path: file })
    assert.isFalse(existsSync(`${outside}/missing.html`))
    assert.isTrue(yield* allowedFile(agent, "c10", "Write", `${d}/new/dir/x.html`))
    const code = yield* runningTask("default")
    yield* (yield* TaskRepo).write(code.task, { group_name: "Shop" }, AT)
    yield* asked(code.agent, "c11", "Write", { file_path: `${dataDir.documents(code.task)}/a` })
  })
})

describe("Permissions: a learning subject's thread (HE-127)", () => {
  test("writes its own folder without asking, as a scratch task does, and asks before writing the project's repository", function* () {
    const { task, agent } = yield* runningTask("default", "learning")
    const [sql, dataDir] = [yield* SqlClient.SqlClient, yield* DataDir]
    const repo = `${dataDir.root}/repo`
    yield* sql`INSERT INTO projects (id, profile_id, name, key, repo_path, scratch_path, worktrees_root, created_at) VALUES ('pr', 'p', 'Roadbook', 'RB', ${repo}, ${`${repo}/s`}, ${`${repo}/w`}, ${AT})`.pipe(
      Effect.orDie,
    )
    yield* sql`UPDATE tasks SET project_id = 'pr', learning_subject_id = 's-1' WHERE id = ${task}`.pipe(Effect.orDie)
    is(threadKindOf(yield* taskRow(task))._tag, "Learning")
    const d = dataDir.documents(task)
    assert.isTrue(yield* allowedFile(agent, "c1", "Write", `${d}/quiz/q1.md`))
    assert.isTrue(yield* allowedFile(agent, "c2", "Edit", `${d}/notes.md`))
    yield* asked(agent, "c3", "Write", { file_path: `${repo}/src/main.ts` })
  })
})

describe("Permissions: the assistant's workspace (6.7)", () => {
  test("the assistant writes its workspace without asking, and only it", function* () {
    const { task, agent } = yield* runningTask("default", "assistant")
    yield* (yield* TaskRepo).write(task, { work_dir: `assistants/${task}` }, AT)
    const dataDir = yield* DataDir
    const ws = `${dataDir.root}/assistants/${task}`
    mkdirSync(ws, { recursive: true })
    assert.isTrue(yield* allowedFile(agent, "c1", "Write", `${ws}/MEMORY.md`))
    assert.isTrue(yield* allowedFile(agent, "c2", "Write", `${ws}/memory/2026-11-04.md`))
    yield* asked(agent, "c3", "Write", { file_path: `${dataDir.root}/assistants/other/MEMORY.md` })
    yield* asked(agent, "c4", "Write", { file_path: `${ws}/../x.md` })
  })
})

const assistant = (rules: ReadonlyArray<readonly [string, RuleDecision]>, mode: PermissionMode = "default") =>
  Effect.gen(function* () {
    const made = yield* runningTask(mode, "assistant")
    yield* (yield* ApprovalRules).set(P, { rules: rules.map(([tool, decision]) => ({ tool, decision })), expiry_minutes: 30 })
    return made
  })
const mailAssistant = (mode: PermissionMode = "default") => assistant([["mcp__g__send*", "ask"]], mode)
const log = Effect.flatMap(ApprovalRules, (r) => r.log({ profile_id: P })).pipe(
  Effect.map((es) => es.map((a) => `${a.tool_name}:${a.decision}:${a.outcome}:${a.answered_by}`).toReversed()),
)
const turnBy = (task: TaskId, agent: FakeAgent, routine: boolean) =>
  Effect.gen(function* () {
    const n = yield* (yield* Threads).userMessage(task, "check the mail", routine ? { routine: true } : {})
    yield* (yield* RunRepo).update(agent.run.id, { write_no: n })
    return { ...agent, run: yield* agent.row }
  })

describe("Permissions: the board's own approvals", () => {
  test("are asked whatever the mode, listed for the board, and give the input approved", function* () {
    const { task, agent } = yield* runningTask("bypassPermissions")
    const permissions = yield* Permissions
    const input = {
      project: null,
      task: { id: task, key: null, title: "A task" },
      delete: { id: "t-9", key: "S-9", title: "Old", status: "todo", branch: null, running: false },
      delete_branch: false,
      reason: "It's done elsewhere",
    }
    const approved = yield* Effect.forkChild(permissions.approve({ run: agent.run, call_id: "d1" }, "delete_task", "delete_task", input))
    const id = yield* permissions.asking("d1")
    is((yield* taskRow(task)).attention_reason, "Delete a task?")
    eq(
      (yield* permissions.approvals).map((a) => `${a.request_id}:${a.kind}:${a.tool_name}:${a.status}`),
      [`${id}:delete_task:delete_task:pending`],
    )
    eq(yield* permissions.asked("d1"), Option.some(input))
    yield* answer(id, { decision: "allow_always" })
    const shown = yield* card(task, id)
    eq([yield* Fiber.join(approved), (yield* taskRow(task)).auto_allow, yield* permissions.approvals], [Result.succeed(input), [], []])
    eq([shown["kind"], shown["status"]], ["delete_task", "allowed"])
  })
})

describe("Permissions: approval rules and expiry", () => {
  test("an ask rule asks the user even in Bypass, and each time", function* () {
    const rules = [
      ["mcp__g__send*", "ask"],
      ["mcp__g__get*", "allow"],
    ] as const
    const { task, agent } = yield* assistant(rules, "bypassPermissions")
    eq([(yield* decided(agent, "a", "Bash")).behavior, (yield* decided(agent, "b", "mcp__g__get_mail")).behavior], ["allow", "allow"])
    const input = { to: "bob@example.com", subject: "Hi" }
    const p = yield* asked(agent, "c", "mcp__g__send_mail", input)
    const shown = yield* card(task, p.id)
    eq(shown["rule"], { tool: "mcp__g__send*", decision: "ask" })
    is(shown["expires_at"], undefined, "the user started this run")
    yield* (yield* Permissions).applyMode(task)
    eq([(yield* row(p.id)).status, yield* log], ["pending", ["mcp__g__send_mail:ask:pending:null"]])
    yield* answer(p.id, { decision: "allow_always" })
    eq(yield* Fiber.join(p.told), { behavior: "allow", updatedInput: input })
    eq([(yield* taskRow(task)).auto_allow, yield* log], [[], ["mcp__g__send_mail:ask:allowed:user"]])
    const again = yield* asked(agent, "d", "mcp__g__send_mail", { to: "eve@example.com" })
    yield* answer(again.id, { decision: "deny" }, "push")
    const [latest] = yield* (yield* ApprovalRules).log({ profile_id: P })
    eq(
      [(yield* Fiber.join(again.told)).behavior, latest?.outcome, latest?.answered_by, latest?.summary, latest?.request_id],
      ["deny", "denied", "push", "to: eve@example.com", again.id],
    )
  })

  test("a mail sent as the user edited it: Claude runs it so, the thread and the action log say what was sent", function* () {
    const { task, agent } = yield* assistant([["mcp__google__send*", "ask"]])
    const input = { to: "kim@example.com", subject: "Invoice", body: "Paid.", body_format: "plain" }
    const p = yield* asked(agent, "c", "mcp__google__send_gmail_message", input)
    const edited = { ...input, to: "kim@example.org", body: "Paid on Monday." }
    yield* expectTag(answer(p.id, { decision: "deny", input: edited }), "Invalid")
    yield* answer(p.id, { decision: "allow", input: edited })
    const [shown, stored, [latest]] = [
      yield* card(task, p.id),
      yield* (yield* ThreadStore).request(task, p.id),
      yield* (yield* ApprovalRules).log({ profile_id: P }),
    ]
    eq(yield* Fiber.join(p.told), { behavior: "allow", updatedInput: edited })
    eq([shown["status"], shown["edited"], stored?.request.type === "permission" ? stored.request.input : null], ["allowed", true, edited])
    eq([latest?.outcome, latest?.summary], ["allowed", "body: Paid on Monday., body_format: plain, subject: Invoice, to: kim@example.org"])
    const again = yield* asked(agent, "d", "mcp__google__send_gmail_message", input)
    yield* answer(again.id, { decision: "allow", input: { ...input } })
    eq([yield* Fiber.join(again.told), (yield* card(task, again.id))["edited"]], [{ behavior: "allow", updatedInput: input }, undefined])
  })

  test("an edited input is refused for a question, and for a Codex run's prompt", function* () {
    const { agent } = yield* runningTask()
    const q = yield* asked(agent, "q", "AskUserQuestion", twoQuestions)
    yield* expectTag(answer(q.id, { decision: "allow", input: { questions: [] } }), "Invalid")
    const permissions = yield* Permissions
    const req = {
      tool_name: "mcp__google__send_gmail_message",
      input: { message: "Send?", arguments: { to: "a@b.c" } },
      tool_use_id: null,
      codex: { id: 7, method: "mcpServer/elicitation/request" },
    }
    const told = yield* Effect.forkChild(permissions.ask({ run: agent.run, call_id: "x" }, req))
    const id = yield* permissions.asking("x")
    yield* expectTag(answer(id, { decision: "allow", input: { message: "Send?", arguments: { to: "d@e.f" } } }), "Invalid")
    yield* answer(id, { decision: "allow" })
    is((yield* Fiber.join(told)).behavior, "allow")
  })

  test("never rules block, and Don't ask denies what a rule asks", function* () {
    const rules = [
      ["mcp__g__send*", "ask"],
      ["mcp__g__*delete*", "never"],
    ] as const
    const { task, agent } = yield* assistant(rules)
    eq(yield* decided(agent, "a", "mcp__g__delete_mail", { id: "m1" }), deny(blockedReason("mcp__g__*delete*")))
    yield* setMode(task, "dontAsk")
    eq(yield* decided(agent, "b", "mcp__g__send_mail"), deny(DONT_ASK_DENIAL))
    eq([yield* pending(), yield* log], [[], ["mcp__g__delete_mail:never:blocked:rule", "mcp__g__send_mail:ask:denied:mode"]])
    const other = yield* runningTask("bypassPermissions")
    is((yield* decided(other.agent, "c", "mcp__g__delete_mail")).behavior, "allow")
  })

  test("prompts from routine runs are denied once they expire", function* () {
    const { task, agent } = yield* mailAssistant()
    const routine = yield* turnBy(task, agent, true)
    const p = yield* asked(routine, "r1", "mcp__g__send_mail", { to: "bob@example.com" })
    const at = (yield* row(p.id)).expires_at
    const bash = yield* asked(routine, "r2", "Bash", { command: "make" })
    eq([at, (yield* card(task, p.id))["expires_at"], (yield* taskRow(task)).status], ["1970-01-01T00:30:00.000Z", at, "needs_attention"])
    yield* TestClock.adjust("29 minutes")
    is((yield* row(p.id)).status, "pending")
    yield* TestClock.adjust("1 minute")
    eq([yield* Fiber.join(p.told), yield* Fiber.join(bash.told)], [deny(EXPIRED_UNANSWERED), deny(EXPIRED_UNANSWERED)])
    for (const id of [p.id, bash.id]) {
      const shown = yield* card(task, id)
      eq([shown["status"], shown["note"]], ["expired", EXPIRED_UNANSWERED])
    }
    eq([(yield* taskRow(task)).status, yield* log], ["in_progress", ["mcp__g__send_mail:ask:expired:expiry"]])
    yield* expectTag(answer(p.id, { decision: "allow" }), "PromptNotPending")
  })

  test("only routine runs' prompts expire, only if the profile says so, and only in the assistant's threads", function* () {
    const { task, agent } = yield* assistant([])
    const mine = yield* asked(yield* turnBy(task, agent, false), "u", "Bash", {})
    yield* (yield* ApprovalRules).set(P, { expiry_minutes: 0 })
    const routine = yield* asked(yield* turnBy(task, agent, true), "r", "Bash", {})
    const other = yield* runningTask()
    const theirs = yield* asked(yield* turnBy(other.task, other.agent, true), "o", "Bash", {})
    for (const p of [mine, routine, theirs]) is((yield* row(p.id)).expires_at, null)
    yield* TestClock.adjust("2 hours")
    is((yield* pending()).length, 3)
  })

  test("a prompt a rule asked whose run ends is logged as expired", function* () {
    const { task, agent } = yield* mailAssistant()
    const p = yield* asked(agent, "c", "mcp__g__send_mail", {})
    yield* expireTask(task)
    eq([yield* Fiber.join(p.told), yield* log], [deny(EXPIRED), ["mcp__g__send_mail:ask:expired:ended"]])
  })

  test("a prompt that expired while the board was down is denied when its call comes again", function* () {
    const { task, agent } = yield* mailAssistant()
    const routine = yield* turnBy(task, agent, true)
    const p = yield* asked(routine, "r", "mcp__g__send_mail", {})
    yield* Fiber.interrupt(p.told)
    yield* TestClock.adjust("35 minutes")
    eq([yield* decided(routine, "r", "mcp__g__send_mail"), yield* log], [deny(EXPIRED_UNANSWERED), ["mcp__g__send_mail:ask:expired:expiry"]])
  })
})

const output = (agent: FakeAgent, lines: ReadonlyArray<unknown>) =>
  Effect.gen(function* () {
    const [handler, fs] = [yield* RunOutput, yield* FileSystem.FileSystem]
    for (const line of lines) {
      yield* agent.write([line])
      const end = Number((yield* fs.stat(`${agent.dir}/out.jsonl`).pipe(Effect.orDie)).size)
      yield* handler.handle(yield* agent.row, yield* Schema.encodeEffect(Json)(line).pipe(Effect.orDie), end)
    }
  })

const canUseTool = (request_id: string, tool_name: string, input: unknown, tool_use_id = `toolu_${request_id}`) => ({
  type: "control_request",
  request_id,
  request: { subtype: "can_use_tool", tool_name, input, tool_use_id },
})
const responses = (agent: FakeAgent) =>
  Effect.map(agent.input, (ls) =>
    ls.flatMap((l) => (typeof l === "object" && l !== null && Reflect.get(l, "type") === "control_response" ? [Reflect.get(l, "response")] : [])),
  )
const waitingOn = (agent: FakeAgent, requestId: string) => Effect.flatMap(Permissions, (p) => p.asking(promptCallId(agent.run.id, requestId)))
const answeredOn = (agent: FakeAgent, requestId: string) => Effect.flatMap(Permissions, (p) => p.settled(promptCallId(agent.run.id, requestId)))
const emitAndWait = (agent: FakeAgent, id: string, tool: string, input: unknown) =>
  output(agent, [canUseTool(id, tool, input)]).pipe(Effect.andThen(waitingOn(agent, id)))
const allowResp = (request_id: string, updatedInput: unknown, updatedPermissions?: ReadonlyArray<unknown>) => ({
  subtype: "success",
  request_id,
  response: updatedPermissions === undefined ? { behavior: "allow", updatedInput } : { behavior: "allow", updatedInput, updatedPermissions },
})

describe("Permissions: can_use_tool on the run's output", () => {
  test("a prompt on the output is asked, linked to its call, and answered on the input", function* () {
    const { task, agent } = yield* runningTask()
    const call = {
      type: "assistant",
      message: { id: "m1", role: "assistant", content: [{ type: "tool_use", id: "toolu_r1", name: "Bash", input: { command: "ls" } }] },
    }
    yield* output(agent, [call, canUseTool("r1", "Bash", { command: "ls" })])
    const id = yield* waitingOn(agent, "r1")
    const request = (yield* (yield* ThreadStore).request(task, id))?.request
    eq([request?.type, request?.tool_call_id], ["permission", "toolu_r1"])
    yield* answer(id, { decision: "allow" })
    yield* answeredOn(agent, "r1")
    eq(yield* responses(agent), [allowResp("r1", { command: "ls" })])
    yield* output(agent, [canUseTool("r1", "Bash", { command: "ls" })])
    is((yield* responses(agent)).length, 1)
  })

  test("the thread's mode now decides what it asks, and a plan approved into a mode switches Claude to it", function* () {
    const { task, agent } = yield* runningTask("bypassPermissions")
    yield* output(agent, [canUseTool("r1", "Bash", { command: "ls" })])
    yield* setMode(task, "plan")
    yield* answer(yield* emitAndWait(agent, "r2", "ExitPlanMode", { plan: "Do it" }), { decision: "allow", mode: "auto" })
    yield* answeredOn(agent, "r2")
    eq(yield* responses(agent), [
      allowResp("r1", { command: "ls" }),
      allowResp("r2", { plan: "Do it" }, [{ type: "setMode", mode: "auto", destination: "session" }]),
    ])
  })

  test("a prompt Claude cancels expires unanswered", function* () {
    const { task, agent } = yield* runningTask()
    const id = yield* emitAndWait(agent, "r1", "Bash", { command: "ls" })
    yield* output(agent, [{ type: "control_cancel_request", request_id: "r1" }])
    const t = yield* taskRow(task)
    eq([(yield* row(id)).status, yield* responses(agent), t.status, t.attention_reason], ["expired", [], "in_progress", null])
  })

  test("a run's end expires what it asked (AgentRequests' ended): its own, or its thread's when no later run started", function* () {
    const { task, agent } = yield* runningTask()
    const first = yield* emitAndWait(agent, "r1", "Bash", { command: "ls" })
    const later = yield* fakeAgent({ task })
    const second = yield* emitAndWait(later, "r2", "AskUserQuestion", twoQuestions)
    const requests = yield* AgentRequests
    yield* requests.ended(agent.run, false)
    eq([(yield* row(first)).status, (yield* row(second)).status], ["expired", "pending"])
    yield* requests.ended(later.run, true)
    eq([(yield* row(second)).status, yield* responses(agent)], ["expired", []])
  })

  test("after a restart an open prompt is found again and answered", function* () {
    const { task, agent } = yield* runningTask()
    const [permissions, sql] = [yield* Permissions, yield* SqlClient.SqlClient]
    yield* sql`INSERT INTO permission_requests (id, task_id, write_no, tool_name, input, status, call_id, created_at, run_id, control_id) VALUES ('old', ${task}, 0, 'Bash', '{"command":"ls"}', 'allowed', ${promptCallId(agent.run.id, "r1")}, ${AT}, ${agent.run.id}, 'r1')`.pipe(
      Effect.orDie,
    )
    yield* permissions.resume(agent.run)
    yield* answeredOn(agent, "r1")
    eq(yield* responses(agent), [allowResp("r1", { command: "ls" })])
    assert.isTrue((yield* row(RequestId.make("old"))).answered)
    const other = yield* runningTask()
    const stale = yield* emitAndWait(other.agent, "r2", "Bash", {})
    yield* sql`UPDATE runs SET status = 'exited' WHERE id = ${other.agent.run.id}`.pipe(Effect.orDie)
    yield* permissions.expireOrphans
    is((yield* row(stale)).status, "expired")
  })
})

describe("Permissions: a message from the user skips what is open", () => {
  test("tool calls, what a rule asked and the board's approvals are skipped; questions and plans wait", function* () {
    const { task, agent } = yield* mailAssistant()
    const permissions = yield* Permissions
    const [bash, ruled, question, plan] = [
      yield* asked(agent, "b", "Bash", { command: "rm -rf build" }),
      yield* asked(agent, "r", "mcp__g__send_mail", { to: "bob@example.com" }),
      yield* asked(agent, "q", "AskUserQuestion", twoQuestions),
      yield* asked(agent, "p", "ExitPlanMode", { plan: "Do it" }),
    ]
    const input = { project: null, task: { id: task, key: null, title: "A task" }, delete: { id: "t-9" }, delete_branch: false, reason: "Done" }
    const approval = yield* Effect.forkChild(permissions.approve({ run: agent.run, call_id: "d" }, "delete_task", "delete_task", input))
    const deletion = yield* permissions.asking("d")
    is(yield* skipFor(task), 3)
    eq([yield* Fiber.join(bash.told), yield* Fiber.join(ruled.told), yield* Fiber.join(approval)], [deny(SKIPPED), deny(SKIPPED), Result.fail(SKIPPED)])
    for (const id of [bash.id, ruled.id, deletion]) {
      const request = (yield* (yield* ThreadStore).request(task, id))?.request
      eq([(yield* row(id)).status, (yield* card(task, id))["status"], request?.resolution], ["skipped", "skipped", { outcome: "deny", message: SKIPPED }])
    }
    eq([(yield* permissions.approvals).length, (yield* row(question.id)).status, (yield* row(plan.id)).status], [0, "pending", "pending"])
    eq(yield* log, ["mcp__g__send_mail:ask:skipped:message"])
    yield* expectTag(answer(bash.id, { decision: "allow" }), "PromptNotPending")
    eq([yield* skipFor(task), (yield* taskRow(task)).status], [0, "needs_attention"])
  })

  it.effect("an /output-style alone skips nothing; one with a message after it does", () =>
    Effect.gen(function* () {
      const { task, agent } = yield* runningTask()
      const { id, told } = yield* asked(agent, "b", "Bash", { command: "ls" })
      const messages = yield* UserMessages
      yield* messages.send(task, "/output-style Explanatory")
      yield* messages.send(task, "/output-style")
      is((yield* row(id)).status, "pending")
      yield* messages.send(task, "/output-style Explanatory\n\nAttached files:\n- a.png")
      eq([yield* Fiber.join(told), (yield* row(id)).status], [deny(SKIPPED), "skipped"])
    }).pipe(Effect.provide(UserMessages.layer), Effect.scoped, Effect.provide(TestBoard())),
  )

  test("an answer and a message at the same moment: only the first settles it", function* () {
    const { task, agent } = yield* runningTask()
    const { id, told } = yield* asked(agent, "b", "Bash", { command: "ls" })
    const [answered, skipped] = yield* Effect.all([Effect.result(answer(id, { decision: "allow" })), skipFor(task)], { concurrency: 2 })
    const [status, decision] = [(yield* row(id)).status, yield* Fiber.join(told)]
    if (Result.isSuccess(answered)) eq([skipped, status, decision.behavior], [0, "allowed", "allow"])
    else eq([skipped, status, decision, answered.failure._tag], [1, "skipped", deny(SKIPPED), "PromptNotPending"])
    const t = yield* taskRow(task)
    eq([t.status, t.attention_reason], ["in_progress", null])
  })

  test("a can_use_tool prompt, a subagent's too, is denied on the run's input", function* () {
    const { task, agent } = yield* runningTask()
    yield* output(agent, [canUseTool("r1", "Bash", { command: "ls" }), canUseTool("r2", "Edit", { file_path: "/x" }, "toolu_sub")])
    for (const r of ["r1", "r2"]) yield* waitingOn(agent, r)
    is(yield* skipFor(task), 2)
    for (const r of ["r1", "r2"]) yield* answeredOn(agent, r)
    const sent = yield* responses(agent)
    eq(sent.map((r) => String(Reflect.get(r, "request_id"))).toSorted(), ["r1", "r2"])
    for (const r of sent) eq(Reflect.get(r, "response"), deny(SKIPPED))
  })
})
