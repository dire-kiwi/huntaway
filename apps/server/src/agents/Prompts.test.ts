import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { TaskId } from "@huntaway/contracts"
import { gitRepo, tempDir, TestBoard } from "@huntaway/testing"
import { Assistant } from "../assistant/Assistant.ts"
import { Actor } from "../platform/Changes.ts"
import { DataDir } from "../platform/DataDir.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { Pens } from "../tasks/Pens.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { Prompts } from "./Prompts.ts"
import { insertTask } from "./tests/helpers.ts"

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) => effect.pipe(Effect.scoped, Effect.provide(TestBoard()))
const board = Effect.gen(function* () {
  const profiles = yield* Profiles
  const me = yield* profiles.create({ name: "me" })
  yield* profiles.create({ name: "work", agent_access: ["me"] })
  const project = yield* (yield* Projects).create({ profile_id: me.id, name: "Web", key: "WEB", repo_path: yield* gitRepo })
  return { me, project }
})
const sys = (id: TaskId, codex = false, permission_mode: "default" | "plan" = "default") =>
  Effect.flatMap(Prompts, (p) => p.system(id, { codex, permission_mode }))

describe("Prompts", () => {
  it.effect("builds system, start, project-assistant, and pen prompts with board context (HE-163)", () =>
    run(
      Effect.gen(function* () {
        const prompts = yield* Prompts
        const tasks = yield* Tasks
        const assistant = yield* Assistant
        const pens = yield* Pens
        const { me, project } = yield* board

        const task = yield* tasks.create({ project_id: project.id, title: "Fix it", description: "It's broken.", labels: ["plan"] }, Actor.user)
        const text = yield* sys(task.id)
        assert.isTrue(
          text.startsWith(`You are an agent working on task WEB-1 ("Fix it") on the Huntaway board. Project: Web (repository ${project.repo_path}).`),
          text,
        )
        assert.include(text, "you make a plan.")
        assert.include(text, `If ${(yield* DataDir).documents(task.id)}/plan.html exists`)
        assert.isTrue(text.endsWith('\n\nYour profile on the board is "me". Your board tools also reach these profiles\' boards: work.'), text)
        assert.include(yield* sys(task.id, true, "plan"), "You are in plan mode")

        const done = yield* tasks.create({ project_id: project.id, title: "Old work" }, Actor.user)
        yield* tasks.update(done.id, { status: "done" }, Actor.user)
        const pa = yield* sys((yield* assistant.get({ profile: me.id, project: project.id })).id)
        assert.isTrue(pa.startsWith("You are the assistant of the project Web (key WEB) on this Huntaway profile: one long-lasting conversation"), pa)
        assert.include(pa, `The project's repository is ${project.repo_path}`)
        assert.include(pa, "- WEB-1: Fix it (todo)")
        assert.notInclude(pa, "Old work")
        assert.include(pa, "`create_task` in project WEB")
        assert.include(pa, "Don't change the repository, commit, push, open or merge pull requests yourself.")
        assert.isTrue((yield* sys((yield* assistant.get(me.id)).id)).startsWith("You are the personal assistant of this Huntaway profile"))

        const api = yield* (yield* Projects).create({ profile_id: me.id, name: "Api", key: "API", repo_path: `${yield* tempDir}/api` })
        const t3 = yield* tasks.create({ project_id: project.id, title: "Fix it", description: "Like API." }, Actor.user)
        assert.strictEqual(
          yield* prompts.start(t3.id, "See WEB-1 and WEB-9."),
          `# WEB-3: Fix it\n\nLike API.\n\n---\n\nStart working on this task.\n\nSee WEB-1 and WEB-9.\n\n[Mentions, from the board:\n- API: project "Api" (repository ${api.repo_path})\n- WEB-1: task "Fix it" in project "Web" (todo)]`,
        )
        const scratch = yield* tasks.create({ profile_id: me.id, title: "Ask" }, Actor.user)
        assert.isTrue((yield* prompts.start(scratch.id, "")).startsWith("# S-1: Ask\n"))

        const today = yield* pens.create({ profile_id: me.id, name: "Today" })
        yield* tasks.update(task.id, { pen: "Today" }, Actor.user)
        yield* insertTask({ id: "pen-thread", profile_id: me.id, task_type: "pen", pen_id: today.id, title: "Pen: Today", number: 1 })
        const penText = yield* sys(TaskId.make("pen-thread"))
        assert.isTrue(penText.startsWith("You look after one pen of this Huntaway profile, in thread S-1 (id pen-thread)"), penText)
        assert.isTrue(
          penText.endsWith(
            `\n\nYour pen, as it was when this run started: "Today" (id ${today.id}), with this task (key, status, project, title):\n- WEB-1 [todo] (Web) Fix it`,
          ),
          penText,
        )
        yield* pens.delete(today.id, Actor.user)
        assert.isTrue((yield* sys(TaskId.make("pen-thread"))).endsWith("\n\nYour pen has been deleted: tell the user, and don't make tasks in a pen for it."))
      }),
    ),
  )

  it.effect("previews a new thread with its options, host defaults, and first config runtime", () =>
    run(
      Effect.gen(function* () {
        const prompts = yield* Prompts
        const { me, project } = yield* board
        const base = yield* prompts.preview(project.id, {})
        assert.deepStrictEqual([base.runtime, base.permission_mode], ["claude", "default"])
        assert.isTrue(base.text.startsWith('You are an agent working on task WEB-1 ("Task title") on the Huntaway board.'), base.text)
        assert.include(base.text, `worktree at ${project.worktrees_root}/1-task-title on branch \`ia/web-1-task-title\` (branched from \`main\`)`)
        assert.isTrue(base.text.endsWith("Your board tools also reach these profiles' boards: work."), base.text)
        assert.strictEqual((yield* prompts.preview(project.id, {})).text, base.text)
        assert.deepStrictEqual(yield* (yield* Tasks).list({ _tag: "ByProject", project_id: project.id }), [])

        const checkPreview = (
          opts: Parameters<Prompts["Service"]["preview"]>[1],
          rt: string,
          mode: string,
          inc: ReadonlyArray<string>,
          exc: ReadonlyArray<string>,
        ) =>
          Effect.map(prompts.preview(project.id, opts), (p) => {
            assert.deepStrictEqual([p.runtime, p.permission_mode], [rt, mode])
            for (const s of inc) assert.include(p.text, s)
            for (const s of exc) assert.notInclude(p.text, s)
          })
        yield* checkPreview(
          { labels: ["diagram", "plan"] },
          "claude",
          "default",
          ["This task has the labels plan, diagram on the board", "<task id>/plan.html"],
          [],
        )
        yield* checkPreview({ worktree: false }, "claude", "default", [], ["worktree", "open a pull request"])
        yield* checkPreview({ type: "scratch" }, "claude", "default", ["This scratch task is in the project Web"], ["worktree at"])
        yield* checkPreview({ runtime: "codex", permission_mode: "plan" }, "codex", "plan", ["You are in plan mode"], [])
        yield* checkPreview({ permission_mode: "plan" }, "claude", "plan", [], ["You are in plan mode"])

        yield* (yield* HostSettings).update({ default_permission_mode: "plan" })
        yield* checkPreview({ runtime: "codex" }, "codex", "plan", ["You are in plan mode"], [])
        yield* checkPreview({ runtime: "codex", permission_mode: "default" }, "codex", "default", [], ["You are in plan mode"])

        const codex = yield* (yield* AgentConfigs).create({ name: "Codex", agent: "codex" })
        yield* (yield* Profiles).update(me.id, { claude_config_ids: [codex.id] })
        assert.strictEqual((yield* prompts.preview(project.id, {})).runtime, "codex")
        assert.strictEqual((yield* prompts.preview(project.id, { runtime: "claude" })).runtime, "claude")
      }),
    ),
  )
})
