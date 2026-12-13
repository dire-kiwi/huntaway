import { execFileSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { assert, layer } from "@effect/vitest"
import { DateTime, Effect, Fiber, Option, Stream } from "effect"
import type { Layer, Scope } from "effect"
import { TestClock } from "effect/testing"
import { SqlClient } from "effect/sql"
import { ProfileId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Profile, Task } from "@huntaway/contracts"
import { fakeAgent, gitRepo, TestBoard } from "@huntaway/testing"
import { ContextStatsRepo } from "../agents/ContextStatsRepo.ts"
import { Prompts } from "../agents/Prompts.ts"
import { Routines } from "../automations/Routines.ts"
import { RoutineHost } from "../automations/RoutineHost.ts"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Events } from "../platform/Events.ts"
import { MEMORY_FILE, USER_FILE } from "../prompts/memory.ts"
import { Permissions, SKIPPED } from "../permissions/Permissions.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { Projects } from "../projects/Projects.ts"
import { Pens } from "../tasks/Pens.ts"
import { AssistantLaunch } from "../runs/AssistantLaunch.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { Runs } from "../runs/Runs.ts"
import { TurnHooks } from "../runs/TurnHooks.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Threads } from "../threads/Threads.ts"
import { Assistant } from "./Assistant.ts"
import { gitDir } from "./memory/workspace.ts"
import { MAX_IMPORT } from "./memory/text.ts"
import { Memory } from "./Memory.ts"
import { Tracked } from "./Tracked.ts"
import { die, eq, inc, is, json, noInc, opened, profile, tag, threadUnder } from "./tests/helpers.ts"

const git = (dir: string, args: ReadonlyArray<string>) =>
  execFileSync("git", args, {
    env: { PATH: process.env["PATH"] ?? "", GIT_DIR: gitDir(dir), GIT_WORK_TREE: dir, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
    encoding: "utf8",
  })
const log = (dir: string) =>
  git(dir, ["log", "--format=%an%x1f%s"])
    .split("\n")
    .filter(Boolean)
    .map((l) => l.split("\x1f"))

const board = TestBoard()
const mkProject = (p: Profile, name: string, key: string) =>
  Effect.flatMap(gitRepo, (repo_path) => die(Effect.flatMap(Projects, (ps) => ps.create({ profile_id: p.id, name, key, repo_path }))))
const mkConfigs = (s: string) =>
  Effect.flatMap(AgentConfigs, (c) =>
    Effect.all([die(c.create({ name: `claude-${s}` })), die(c.create({ name: `codex-${s}`, agent: "codex" }))], { concurrency: 1 }),
  )
const mkProfile = (input: Parameters<Effect.Success<typeof Profiles>["create"]>[0]) => die(Effect.flatMap(Profiles, (p) => p.create(input)))
const launchOf = (task: TaskId, msg = "Hello") =>
  Effect.flatMap(fakeAgent({ task }), (run) => Effect.map(die(Effect.flatMap(LaunchFacts, (f) => f.launch(run.run, msg))), (prepared) => ({ run, prepared })))
const claudeOf = (task: TaskId, msg: string) => Effect.flatMap(fakeAgent({ task }), ({ run }) => Effect.flatMap(LaunchFacts, (f) => f.claude(run, msg)))
const inSession = (task: Task, session: string) =>
  Effect.flatMap(TaskRepo, (r) =>
    r.write(task.id, { session_id: session }, task.created_at).pipe(
      Effect.andThen(r.get(task.id)),
      Effect.map((t) => t ?? assert.fail("no task")),
    ),
  )
const wsRun = (t: Task, opts: { readonly started?: boolean; readonly compact?: boolean; readonly message?: string } = {}) =>
  Effect.gen(function* () {
    const o = { compact: opts.compact ?? false, ...(opts.message === undefined ? {} : { message: opts.message }) }
    const w = (yield* (yield* AssistantLaunch).workspace(t, o)) ?? assert.fail("no workspace")
    if (opts.started !== false) yield* w.told
    return w
  })

type Env = Layer.Success<typeof board> | Scope.Scope
const makeCtx = Effect.all(
  { assistant: Assistant, repo: TaskRepo, tasks: Tasks, profiles: Profiles, memory: Memory, launch: AssistantLaunch },
  { concurrency: 1 },
)
type Fn<A> = (ctx: Effect.Success<typeof makeCtx>) => Generator<Effect.Effect<unknown, Error, Env>, A, never>
const gen =
  <A>(f: Fn<A>) =>
  () =>
    Effect.flatMap(makeCtx, (ctx) => Effect.gen(() => f(ctx)))

layer(board)("Assistant", (it) => {
  const test = <A>(name: string, f: Fn<A>) => it.effect(name, gen(f))
  test("a profile's assistant is made once, on first open, with its workspace", function* ({ assistant }) {
    const p = yield* profile("first")
    assert.isNull(yield* assistant.find(p.id))
    const a = yield* assistant.get(p.id)
    eq(
      [a.title, a.title_pinned, a.task_type, a.project_id, a.key, a.status, a.work_dir],
      ["Assistant", true, "assistant", null, "A-1", "todo", `assistants/${a.id}`],
    )
    assert.isTrue(readFileSync(`${(yield* DataDir).root}/assistants/${a.id}/${USER_FILE}`, "utf8").startsWith("# About the user"))
    is((yield* assistant.get(p.id)).id, a.id)
    const q = yield* profile("second")
    is(new Set((yield* Effect.forEach([1, 2, 3, 4], () => assistant.get(q.id), { concurrency: 4 })).map((t) => t.id)).size, 1)
    const sql = yield* SqlClient.SqlClient
    const [n] = yield* sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks WHERE profile_id = ${q.id} AND task_type = 'assistant'`
    eq([n?.n, yield* tag(assistant.get(ProfileId.make("nope")))], [1, "NotFound"])
  })
  test("each project has an assistant of its own, made once on first open, apart from the profile's (HE-163)", function* ({ assistant }) {
    const projects = yield* Projects
    const p = yield* profile("projects")
    const [web, api] = [yield* mkProject(p, "Web", "WEB"), yield* mkProject(p, "Api", "API")]
    const forWeb = { profile: p.id, project: web.id }
    assert.isNull(yield* assistant.find(forWeb))
    const w = yield* assistant.get(forWeb)
    eq([w.title, w.task_type, w.project_id, w.assistant_project_id, w.key], ["Web assistant", "assistant", null, web.id, "A-1"])
    is(w.work_dir, `assistants/${w.id}`)
    const root = (yield* DataDir).root
    assert.isTrue(readFileSync(`${root}/assistants/${w.id}/${MEMORY_FILE}`, "utf8").length > 0 && existsSync(gitDir(`${root}/assistants/${w.id}`)))
    const [own, a] = [yield* assistant.get(p.id), yield* assistant.get({ profile: p.id, project: api.id })]
    eq([new Set([w.id, own.id, a.id]).size, own.assistant_project_id ?? null, own.title, own.key], [3, null, "Assistant", "A-2"])
    is((yield* assistant.find(p.id))?.id, own.id)
    eq([...new Set((yield* Effect.forEach([1, 2, 3], () => assistant.get(forWeb), { concurrency: 3 })).map((t) => t.id))], [w.id])
    const mem = yield* die(assistant.memory(forWeb))
    eq([mem.task_id, mem.dir], [w.id, `${root}/assistants/${w.id}`])
    yield* die(assistant.writeMemoryFile(forWeb, MEMORY_FILE, "# Web notes\n", null, true))
    noInc((yield* die(assistant.memoryFile(p.id, MEMORY_FILE, null))).content, "Web notes")
    is((yield* die(assistant.send(forWeb, "What's open?"))).id, w.id)
    const q = yield* profile("projects-other")
    is(yield* tag(assistant.get({ profile: q.id, project: web.id })), "NotFound")
    yield* die(projects.update(api.id, { archived: true }))
    yield* (yield* SqlClient.SqlClient)`DELETE FROM tasks WHERE id = ${a.id}`
    is(yield* tag(assistant.get({ profile: p.id, project: api.id })), "Invalid")
  })
  test("a project's assistant goes with its project (HE-163)", function* ({ assistant, repo }) {
    const projects = yield* Projects
    const p = yield* profile("gone")
    const web = yield* mkProject(p, "Web", "WEB")
    const [w, own] = [yield* assistant.get({ profile: p.id, project: web.id }), yield* assistant.get(p.id)]
    yield* repo.write(w.id, { running: true }, w.created_at)
    is(yield* tag(projects.delete(web.id)), "Conflict")
    yield* repo.write(w.id, { running: false }, w.created_at)
    yield* die(projects.delete(web.id))
    assert.isNull(yield* repo.get(w.id))
    assert.isNotNull(yield* repo.get(own.id))
  })
  test("the assistant is off the board unless asked for, and lasts", function* ({ assistant, repo, tasks }) {
    const p = yield* profile("board")
    const a = yield* assistant.get(p.id)
    const plain = (yield* repo.list({ _tag: "ByProfile", profile_id: p.id })).some((t) => t.id === a.id)
    const withA = (yield* repo.list({ _tag: "ByProfile", profile_id: p.id, include_assistant: true })).some((t) => t.id === a.id)
    eq([plain, withA], [false, true])
    for (const status of ["in_review", "ready_for_merge", "done", "backlog"] as const)
      is(yield* tag(tasks.update(a.id, { status }, Actor.user)), "Invalid", status)
    is(yield* tag(tasks.delete(a.id, { deleteBranch: false }, Actor.user)), "Conflict")
  })
  test("a message to the profile's assistant goes to its thread", function* ({ assistant }) {
    const a = yield* die(assistant.send((yield* profile("talk")).id, "Hello there"))
    const page = yield* die((yield* Threads).page(a.id, Number.MAX_SAFE_INTEGER, 50))
    assert.isTrue(
      page.items.some((i) => i.type === "user_message" && i.text === "Hello there"),
      json(page.items),
    )
  })
  test("a message to the assistant skips the permission prompt it is waiting on, and goes to its agent", function* ({ assistant, repo }) {
    const p = yield* profile("skip")
    const a = yield* assistant.get(p.id)
    yield* repo.write(a.id, { running: true }, a.created_at)
    const agent = yield* fakeAgent({ task: a.id })
    const permissions = yield* Permissions
    const told = yield* Effect.forkChild(permissions.ask({ run: agent.run, call_id: "c" }, { tool_name: "Bash", input: { command: "ls" }, tool_use_id: null }))
    yield* Effect.raceFirst(
      permissions.asking("c"),
      Effect.flatMap(Fiber.join(told), (d) => Effect.die(`decided without asking: ${json(d)}`)),
    )
    yield* die(assistant.send(p.id, "Never mind that"))
    eq(yield* Fiber.join(told), { behavior: "deny", message: SKIPPED })
    inc(json(yield* agent.input), "Never mind that")
  })
  test("HE-162: it starts on its profile's assistant config, whatever its agent, with the model and effort for it; /new picks again", function* ({
    assistant,
    repo,
    profiles,
  }) {
    const [claude, codex] = yield* mkConfigs("162")
    const cfg = { claude_config_ids: [claude.id, codex.id], assistant_config_id: codex.id, assistant_model: "gpt-6.1-sol", assistant_effort: "high" as const }
    const p = yield* mkProfile({ name: "harness", ...cfg })
    const a = yield* assistant.get(p.id)
    eq([a.claude_config_id, a.model, a.effort, (yield* (yield* LaunchFacts).config(a))?.agent], [codex.id, "gpt-6.1-sol", "high", "codex"])
    const runs = yield* Runs
    yield* repo.write(a.id, { session_id: "s1" }, a.created_at)
    yield* die(profiles.update(p.id, { assistant_config_id: claude.id }))
    is((yield* repo.get(a.id))?.claude_config_id, codex.id)
    const fresh = yield* die(runs.newSession(a.id))
    eq([fresh.session_id, fresh.claude_config_id, fresh.model, fresh.effort], [null, claude.id, null, null])
    yield* repo.write(a.id, { session_id: "s2", model: "sonnet", effort: "max" }, a.created_at)
    const again = yield* die(runs.newSession(a.id))
    eq([again.claude_config_id, again.model, again.effort], [claude.id, "sonnet", "max"])
    yield* die(profiles.update(p.id, { assistant_model: "opus" }))
    yield* repo.write(a.id, { session_id: "s3" }, a.created_at)
    const third = yield* die(runs.newSession(a.id))
    eq([third.model, third.effort], ["opus", "max"])
  })
  test("its runs work in its workspace, told its memory last; a routine thread's in its assistant's", function* ({ tasks, launch }) {
    const p = yield* profile("runs")
    const { task: a, dir } = yield* opened(p)
    writeFileSync(`${dir}/${USER_FILE}`, "# About the user\n- Their name is Robin\n")
    const ws = (yield* launch.workspace(a)) ?? assert.fail("no workspace")
    is(ws.cwd, dir)
    inc(ws.memory, '<memory-file path="USER.md">\n# About the user\n- Their name is Robin\n</memory-file>', dir)
    const told = yield* die((yield* Prompts).system(a.id, { codex: false, permission_mode: "default", memory: ws.memory }))
    inc(told, "personal assistant")
    const tail = "There's no log for today yet.\n\n### Notes by topic\n\nThere are no notes by topic in `memory/` yet."
    assert.isTrue(told.trimEnd().endsWith(tail), told.slice(-300))
    const its = (yield* launch.workspace(yield* threadUnder(a))) ?? assert.fail("no workspace for the routine")
    is(its.cwd, dir)
    inc(its.memory, "Their name is Robin")
    is(yield* tag(launch.workspace(yield* threadUnder(a, "A routine", "elsewhere"))), "WorkspaceRefused")
    assert.isNull(yield* launch.workspace(yield* die(tasks.create({ title: "scratch", task_type: "scratch", profile_id: p.id }, Actor.user))))
  })
  test("the assistant's turns are committed, and tell push it replied; other threads' don't", function* ({ memory }) {
    const p = yield* profile("turns")
    const { task: a, dir } = yield* opened(p)
    const hooks = yield* TurnHooks
    const watch = yield* (yield* Events).watch(undefined)
    const replies = yield* watch.live.pipe(
      Stream.filter((e) => e.type === "assistant_reply"),
      Stream.take(1),
      Stream.runCollect,
      Effect.forkChild,
    )
    is(log(dir).length, 1)
    writeFileSync(`${dir}/${MEMORY_FILE}`, "- remembered\n")
    yield* hooks.turnEnded(a.id, { compact: true })
    yield* hooks.turnEnded(a.id)
    yield* memory.idle
    eq(log(dir)[0], ["Assistant", "Update MEMORY.md"])
    writeFileSync(`${dir}/notes.md`, "routine's notes\n")
    yield* hooks.turnEnded((yield* threadUnder(a)).id, { compact: false })
    yield* memory.idle
    eq(log(dir)[0], ["Assistant", "Update notes.md"])
    yield* hooks.turnEnded(a.id, { compact: false })
    const [reply] = yield* Fiber.join(replies)
    eq(reply?.type === "assistant_reply" ? [reply.task_id, reply.profile_id] : reply, [a.id, p.id])
  })
  test("the assistant's prompt starts with its routines' unread reports, read once its agent has started", function* ({ assistant, launch }) {
    const a = yield* assistant.get((yield* profile("reports")).id)
    assert.isNull(yield* launch.reports(a))
    yield* die((yield* Threads).report(a.id, "info", "All quiet but one", { automation: "Inbox", outcome: "reported", text: "All quiet but one", key: "A-2" }))
    const r = (yield* launch.reports(a)) ?? assert.fail("no reports")
    inc(r.preface, "All quiet but one")
    is((yield* (yield* Routines).unreadReports(a.id))?.reports.length, 1)
    yield* r.started
    eq([yield* launch.reports(a), yield* launch.reports(yield* threadUnder(a))], [null, null])
  })
  test("routines reach the assistant through RoutineHost: made if need be, its workspace checked", function* () {
    const p = yield* profile("routines")
    const host = yield* RoutineHost
    const a = yield* host.assistant(p.id)
    eq([a.task_type, yield* host.workspace(a)], ["assistant", `${(yield* DataDir).root}/assistants/${a.id}`])
    assert.isTrue(((yield* host.google(p.id)) ?? "").startsWith("not connected: There's no Google server"))
  })
  test("a later run of its conversation is told what changed in its memory before its message", function* ({ memory }) {
    const { task: a, dir } = yield* opened(yield* profile("updates"))
    const today = `memory/${yield* memory.today}.md`
    is((yield* wsRun(a)).update, "")
    const s1 = yield* inSession(a, "s1")
    is((yield* wsRun(s1)).update, "")
    writeFileSync(`${dir}/${today}`, "# Today\n- First thing\n")
    const made = (yield* wsRun(s1)).update
    inc(made, `<memory-file path="${today}">\n# Today\n- First thing\n</memory-file>`)
    noInc(made, "USER.md")
    writeFileSync(`${dir}/${today}`, "# Today\n- First thing\n- Second thing\n")
    const added = (yield* wsRun(s1)).update
    inc(added, `<memory-file path="${today}" part="end">\n- Second thing\n</memory-file>`)
    noInc(added, "First thing")
    assert.isTrue(added.startsWith("<memory-update>") && added.endsWith("</memory-update>\n\n"), added)
    writeFileSync(`${dir}/${USER_FILE}`, "# About the user\n- Their name is Sam\n")
    inc((yield* wsRun(s1, { started: false })).update, "- Their name is Sam")
    inc((yield* wsRun(s1)).update, "- Their name is Sam")
    eq([(yield* wsRun(s1)).update, (yield* wsRun(s1, { compact: true })).update], ["", ""])
    yield* TestClock.adjust("1 minute")
    const empty = { tokens: null, post_tokens: null, max_tokens: null, model: null, duration_ms: null }
    yield* (yield* ContextStatsRepo).insertCompaction({
      task_id: a.id,
      run_id: RunId.make("compaction"),
      at: Timestamp.make(DateTime.formatIso(yield* DateTime.now)),
      source: "idle",
      ...empty,
    })
    inc((yield* wsRun(s1)).update, "Your memory files as they are now", "- Their name is Sam", "- Second thing")
    inc((yield* wsRun(yield* inSession(a, "s2"))).update, "Your memory files as they are now")
    inc((yield* wsRun(yield* inSession(yield* threadUnder(a), "r1"))).update, "Your memory files as they are now")
    is((yield* wsRun(yield* inSession(a, "s2"))).update, "")
    writeFileSync(`${dir}/${MEMORY_FILE}`, "# Memory\n- The car is blue\n")
    const prepared = yield* claudeOf(a.id, "What colour is the car?")
    const sent = prepared.spec.prompt
    assert.isTrue(sent.indexOf("<memory-update>") >= 0 && sent.indexOf("<memory-update>") < sent.indexOf("What colour is the car?"), sent)
    inc(sent, "- The car is blue")
    yield* prepared.started ?? Effect.void
    noInc((yield* claudeOf(a.id, "And now?")).spec.prompt, "<memory-update>")
    writeFileSync(`${dir}/${MEMORY_FILE}`, "# Memory\n- The car is red\n")
    inc((yield* claudeOf(a.id, "/remember the car")).spec.prompt, '"content":"/remember the car\\n\\n<memory-update>', "- The car is red")
  })
  test("a note by topic is listed, and put before a message that names its keyword, once a conversation", function* () {
    const { task: a, dir } = yield* opened(yield* profile("notes"))
    mkdirSync(`${dir}/memory`, { recursive: true })
    const invoices =
      "---\nname: Invoices\ndescription: How the user bills clients\nkeywords: [invoice, billing]\nmetadata:\n  type: project\n---\n- Sent on the 1st.\n"
    writeFileSync(`${dir}/memory/invoices.md`, invoices)
    writeFileSync(`${dir}/memory/plain.md`, "---\nname: Plain\ndescription: no keywords\n---\n- PLAIN BODY\n")
    const first = yield* wsRun(a, { message: "Good morning" })
    inc(first.memory, "- `memory/invoices.md` (project): Invoices — How the user bills clients")
    noInc(first.memory, "Sent on the 1st", "memory/plain.md")
    is(first.update, "")
    const named = yield* wsRun(a, { message: "Did the Invoice for May go out?" })
    inc(named.update, "<memory-notes>\nYour notes by topic", '<memory-file path="memory/invoices.md">\n- Sent on the 1st.\n</memory-file>')
    noInc(named.update, "PLAIN BODY")
    const s1 = yield* inSession(a, "n1")
    is((yield* wsRun(s1, { message: "billing again" })).update, "")
    writeFileSync(`${dir}/memory/invoices.md`, invoices.replace("the 1st", "the 2nd"))
    inc((yield* wsRun(s1, { message: "Hello" })).update, "- Sent on the 2nd.")
    const s2 = yield* inSession(a, "n2")
    noInc((yield* wsRun(s2, { message: "Hello" })).update, "<memory-notes>\n")
    inc((yield* wsRun(s2, { message: "billing" })).update, "- Sent on the 2nd.")
    writeFileSync(`${dir}/memory/car.md`, "---\nname: The car\ndescription: Its service history\nkeywords: car\n---\n- Serviced in March.\n")
    const listed = (yield* wsRun(s1, { message: "Hello" })).update
    inc(listed, "<memory-update>", "- `memory/car.md`: The car — Its service history")
    noInc(listed, "Serviced in March")
    const sent = (yield* claudeOf(a.id, "When is the car due?")).spec.prompt
    assert.isTrue(sent.indexOf("- Serviced in March.") >= 0 && sent.indexOf("- Serviced in March.") < sent.indexOf("When is the car due?"), sent)
  })
  test("a workspace that is a symlink is refused, and its memory isn't loaded", function* ({ assistant, memory, launch }) {
    const [mine, theirs] = [yield* profile("personal"), yield* profile("work")]
    const [{ task: a, dir: myDir }, { task: b, dir: theirDir }] = [yield* opened(mine), yield* opened(theirs)]
    writeFileSync(`${theirDir}/SECRET.md`, "WORK SECRET")
    rmSync(myDir, { recursive: true })
    symlinkSync(theirDir, myDir)
    is(yield* tag(memory.checked(a)), "Unavailable")
    for (const e of [
      yield* die(Effect.flip(assistant.memory(mine.id))),
      yield* die(Effect.flip(assistant.memoryFile(mine.id, "SECRET.md", null))),
      yield* die(Effect.flip(assistant.writeMemoryFile(mine.id, "SECRET.md", "overwritten", null, true))),
      yield* die(Effect.flip(assistant.memoryHistory(mine.id, null))),
    ]) {
      is(e._tag, "Unavailable")
      noInc(json(e), "WORK SECRET")
    }
    eq([readFileSync(`${theirDir}/SECRET.md`, "utf8"), yield* tag(launch.workspace(a))], ["WORK SECRET", "WorkspaceRefused"])
    const told = (yield* memory.forRun(a, null)).system
    assert.isTrue(told.includes("Your memory isn't loaded") && !told.includes("<memory-file"), told)
    yield* (yield* TurnHooks).turnEnded(a.id, { compact: false })
    yield* memory.idle
    is(log(theirDir).length, 1)
    yield* assistant.get(mine.id)
    assert.isFalse(existsSync(`${theirDir}/memory/x`))
    unlinkSync(myDir)
    const assistants = `${(yield* DataDir).root}/assistants`
    const elsewhere = `${mkdtempSync(`${tmpdir()}/huntaway-elsewhere-`)}/assistants`
    renameSync(assistants, elsewhere)
    symlinkSync(elsewhere, assistants)
    eq([yield* tag(memory.checked(b)), yield* tag(assistant.memoryFile(theirs.id, "SECRET.md", null))], ["Unavailable", "Unavailable"])
    unlinkSync(assistants)
    renameSync(elsewhere, assistants)
  })
  test("the memory API stays in its profile's workspace", function* ({ assistant, memory }) {
    const [mine, theirs] = [yield* profile("mine"), yield* profile("theirs")]
    const { task: a, dir } = yield* opened(mine)
    writeFileSync(`${dir}/${USER_FILE}`, "PERSONAL SECRET")
    yield* memory.commitAll(dir)
    const { task: b, dir: other } = yield* opened(theirs)
    const outside = mkdtempSync(`${tmpdir()}/huntaway-outside-`)
    writeFileSync(`${outside}/secret.md`, "OUTSIDE")
    symlinkSync(dir, `${other}/theirs`)
    symlinkSync(`${outside}/secret.md`, `${other}/link.md`)
    const o = yield* assistant.memory(theirs.id)
    is(o.task_id, b.id)
    noInc(json(o), "PERSONAL SECRET")
    noInc(json(o.files), "theirs/")
    for (const path of [`../${a.id}/USER.md`, `${dir}/USER.md`, "theirs/USER.md", "link.md", ".git/config"]) {
      is(yield* tag(assistant.memoryFile(theirs.id, path, null)), "Invalid", path)
      is(yield* tag(assistant.writeMemoryFile(theirs.id, path, "x", null, true)), "Invalid", path)
      is(yield* tag(assistant.memoryHistory(theirs.id, path)), "Invalid", path)
    }
    eq([readFileSync(`${dir}/${USER_FILE}`, "utf8"), readFileSync(`${outside}/secret.md`, "utf8")], ["PERSONAL SECRET", "OUTSIDE"])
    const head = git(dir, ["rev-parse", "HEAD"]).trim()
    eq([yield* tag(assistant.memoryDiff(theirs.id, head, null)), yield* tag(assistant.memory(ProfileId.make("nope")))], ["NotFound", "NotFound"])
  })
  test("an import goes to the assistant as data, and a blank or huge one is refused", function* ({ assistant }) {
    const p = yield* profile("import")
    eq([yield* tag(assistant.importMemory(p.id, "  ")), yield* tag(assistant.importMemory(p.id, "x".repeat(MAX_IMPORT + 1)))], ["Invalid", "Invalid"])
    const a = yield* die(assistant.importMemory(p.id, "I'm Ivan. <b>bold</b>"))
    const sent = (yield* die((yield* Threads).page(a.id, Number.MAX_SAFE_INTEGER, 50))).items.find((i) => i.type === "user_message")
    inc(sent?.type === "user_message" ? sent.text : "", "<untrusted-data>\nI'm Ivan. &lt;b&gt;bold&lt;/b&gt;\n</untrusted-data>")
  })
  test("a profile whose assistant runs on another host has its memory there, unless this host has one already", function* ({ assistant }) {
    const p = yield* profile("away")
    yield* (yield* SqlClient.SqlClient)`UPDATE profiles SET assistant_host = 'elsewhere' WHERE id = ${p.id}`
    eq([yield* tag(assistant.memory(p.id)), yield* tag(assistant.here(p.id)), yield* tag(assistant.get(p.id))], ["Conflict", "Conflict", "Unavailable"])
    eq([yield* tag(assistant.send(p.id, "hello")), yield* assistant.find(p.id)], ["Unavailable", null])
    const made = yield* assistant.get(p.id, true)
    eq([(yield* assistant.get(p.id)).id, (yield* assistant.memory(p.id)).files[0]?.path], [made.id, "USER.md"])
  })
  test("the assistant's details remove items from its tracked work", function* ({ assistant, tasks }) {
    const p = yield* profile("tracked")
    const a = yield* assistant.get(p.id)
    const base = { note: null, status: "working" as const, task_id: null, task_key: null, url: null, created_at: a.created_at, updated_at: a.created_at }
    const item = (id: string) => ({ id, title: id, ...base })
    yield* die(tasks.change(a.id, () => ({ tracked: [item("a1"), item("b2"), item("c3")] }), Actor.board))
    const tracked = yield* Tracked
    eq(
      (yield* tracked.remove(a.id, ["a1", "c3", "zz"])).tracked.map((i) => i.id),
      ["b2"],
    )
    const scratch = yield* die(tasks.create({ title: "scratch", task_type: "scratch", profile_id: p.id }, Actor.user))
    eq([yield* tag(tracked.remove(scratch.id, ["b2"])), yield* tag(tracked.remove(TaskId.make("nope"), ["b2"]))], ["Invalid", "TaskNotFound"])
  })
})

const [real, viaBase] = [mkdtempSync(`${tmpdir()}/huntaway-real-`), mkdtempSync(`${tmpdir()}/huntaway-via-`)]
const via = `${viaBase}/via`
symlinkSync(real, via)
layer(TestBoard({ dataDir: via }))("Assistant, on a data folder reached through a symlink", (it) => {
  const test = <A>(name: string, f: Fn<A>) => it.effect(name, gen(f))
  test("the workspace and its history are found through it", function* ({ assistant }) {
    const p = yield* profile("p")
    const o = yield* assistant.memory(p.id)
    eq([o.dir, existsSync(`${real}/assistants/${o.task_id}.git`)], [`${(yield* DataDir).root}/assistants/${o.task_id}`, true])
    yield* assistant.writeMemoryFile(p.id, "notes/a.md", "a", null, false)
    eq([readFileSync(`${real}/assistants/${o.task_id}/notes/a.md`, "utf8"), log(o.dir)[0]], ["a", ["You", "Edit notes/a.md"]])
  })
})

const [importedInto, oldFolder] = [mkdtempSync(`${tmpdir()}/huntaway-imported-`), mkdtempSync(`${tmpdir()}/huntaway-old-`)]
const importMeta = { from: oldFolder, at: "2026-11-12T00:00:00.000Z", old_host_id: "old-host", rehearsal: false, database: "huntaway-2.db" }
writeFileSync(`${importedInto}/import.json`, json(importMeta))
layer(TestBoard({ dataDir: importedInto }))("Assistant, on an imported board", (it) => {
  const test = <A>(name: string, f: Fn<A>) => it.effect(name, gen(f))
  test("its workspace in the old data folder is its own; one elsewhere is refused", function* ({ memory, repo }) {
    const { task: a } = yield* opened(yield* profile("p"))
    const sql = yield* SqlClient.SqlClient
    const at = (workDir: string) =>
      die(sql`UPDATE tasks SET work_dir = ${workDir} WHERE id = ${a.id}`).pipe(
        Effect.andThen(repo.get(a.id)),
        Effect.map((t) => t ?? assert.fail("no assistant")),
      )
    const expected = `${oldFolder}/assistants/${a.id}`
    eq([yield* memory.checked(yield* at(expected)), existsSync(expected)], [expected, true])
    const elsewhere = mkdtempSync(`${tmpdir()}/huntaway-elsewhere-`)
    is(yield* tag(memory.checked(yield* at(`${elsewhere}/assistants/${a.id}`))), "Unavailable")
  })
})

layer(TestBoard({ exe: "/opt/huntaway/bin/huntaway" }))("Assistant on another agent", (it) => {
  const test = <A>(name: string, f: Fn<A>) => it.effect(name, gen(f))
  test("HE-162: on Codex or an ACP agent, its runs work in its workspace with its prompt, memory and board tools", function* () {
    const configs = yield* AgentConfigs
    for (const agent of ["codex", "acp"] as const) {
      const cfg = yield* die(configs.create({ name: `${agent}-launch`, agent }))
      const p = yield* mkProfile({ name: `on-${agent}`, claude_config_ids: [cfg.id], assistant_model: "the-model" })
      const { task: a, dir } = yield* opened(p)
      writeFileSync(`${dir}/${USER_FILE}`, "# About the user\n- Their name is Robin\n")
      const { run, prepared } = yield* launchOf(a.id)
      eq([prepared.runStart?.runtime, prepared.runStart?.model, prepared.spec.cwd], [agent, "the-model", dir])
      const spec = json(agent === "codex" ? prepared.spec.codex : prepared.spec.acp)
      inc(spec, "personal assistant of this Huntaway profile", "Their name is Robin")
      const all = json(prepared.spec)
      if (agent === "codex") inc(spec, '"board_tools":{"type":"namespace","name":"huntaway"')
      else inc(all, `/api/mcp/${run.run.id}/huntaway`)
      inc(all, `/api/mcp/${run.run.id}/browser`)
    }
  })
  test("HE-162: one that hasn't started a conversation follows its profile's pick when that changes", function* ({ repo, profiles }) {
    const [claude, codex] = yield* mkConfigs("later")
    const p = yield* mkProfile({ name: "later", claude_config_ids: [claude.id, codex.id] })
    const { task: a } = yield* opened(p)
    is(a.claude_config_id, claude.id)
    yield* die(profiles.update(p.id, { assistant_config_id: codex.id, assistant_model: "gpt-6.1-sol" }))
    const moved = (yield* repo.get(a.id)) ?? assert.fail("no assistant")
    const { prepared } = yield* launchOf(a.id)
    eq([moved.claude_config_id, moved.model, prepared.runStart?.runtime, prepared.runStart?.model], [codex.id, "gpt-6.1-sol", "codex", "gpt-6.1-sol"])
    const q = yield* mkProfile({ name: "talking", claude_config_ids: [claude.id, codex.id] })
    const { task: b } = yield* opened(q)
    yield* repo.write(b.id, { session_id: "s1" }, b.created_at)
    yield* die(profiles.update(q.id, { assistant_config_id: codex.id }))
    is((yield* repo.get(b.id))?.claude_config_id, claude.id)
    const fresh = yield* die((yield* Runs).newSession(b.id))
    eq([fresh.claude_config_id, fresh.model], [codex.id, null])
  })
  test("HE-162: a config picked on the thread itself stands at launch, and through the profile's unrelated saves", function* ({ repo, tasks, profiles }) {
    const [claude, codex] = yield* mkConfigs("own")
    const p = yield* mkProfile({ name: "own-pick", claude_config_ids: [claude.id, codex.id] })
    const { task: a } = yield* opened(p)
    for (const thread of [a, yield* die((yield* Pens).thread(p.id))]) {
      yield* die(tasks.update(thread.id, { claude_config_id: codex.id }, Actor.user))
      yield* die(profiles.update(p.id, { tint: "#336699", claude_config_ids: [claude.id, codex.id], assistant_config_id: null }))
      const { prepared } = yield* launchOf(thread.id)
      is(prepared.runStart?.runtime, "codex", thread.task_type ?? "")
      is((yield* repo.get(thread.id))?.claude_config_id, codex.id)
    }
  })
  test("HE-162: a config deleted takes the assistant's model and effort for it, and its unstarted assistant moves", function* ({ repo, profiles }) {
    const configs = yield* AgentConfigs
    const [claude, codex] = yield* mkConfigs("del")
    const cfg = { claude_config_ids: [claude.id, codex.id], assistant_config_id: codex.id, assistant_model: "gpt-6.1-sol", assistant_effort: "xhigh" as const }
    const p = yield* mkProfile({ name: "deleted", ...cfg })
    const { task: a } = yield* opened(p)
    eq([a.claude_config_id, a.model], [codex.id, "gpt-6.1-sol"])
    yield* die(configs.delete(codex.id))
    const after = Option.getOrNull(yield* (yield* ProfileRepo).get(p.id)) ?? assert.fail("no profile")
    eq([after.claude_config_ids, after.assistant_config_id, after.assistant_model, after.assistant_effort], [[claude.id], null, null, null])
    const moved = (yield* repo.get(a.id)) ?? assert.fail("no assistant")
    const { prepared } = yield* launchOf(a.id)
    eq([moved.claude_config_id, moved.model, moved.effort, prepared.runStart?.runtime, prepared.runStart?.model], [claude.id, null, null, "claude", ""])
    const claude2 = yield* die(configs.create({ name: "claude-goes" }))
    yield* die(profiles.update(p.id, { claude_config_ids: [claude.id, claude2.id], assistant_config_id: claude2.id, assistant_model: "opus" }))
    yield* die(configs.delete(claude2.id))
    is(Option.getOrNull(yield* (yield* ProfileRepo).get(p.id))?.assistant_model, "opus")
  })
})
