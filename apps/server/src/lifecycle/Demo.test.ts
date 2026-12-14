import { assert, describe, it } from "@effect/vitest"
import { DateTime, Effect, FileSystem } from "effect"
import { TestBoard } from "@huntaway/testing"
import { TaskId } from "@huntaway/contracts"
import { TaskDocuments } from "../docs/TaskDocuments.ts"
import { DataDir } from "../platform/DataDir.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { DEMO_README, DEMO_TODOS, seedDemo } from "./Demo.ts"

describe("the demo board", () => {
  it.effect("seeds once with --demo and does not seed without --demo or on non-empty boards", () =>
    Effect.all(
      [
        Effect.gen(function* () {
          const [profile, ...others] = yield* (yield* Profiles).list
          assert.deepStrictEqual([profile?.name, others.length], ["Default", 0])
          if (profile === undefined) return
          const dirs = (yield* (yield* AgentConfigs).list).filter((c) => profile.claude_config_ids.includes(c.id)).map((c) => c.config_dir)
          assert.deepStrictEqual(dirs, ["~/.claude"])
          const [project] = yield* (yield* Projects).list(profile.id, false)
          const dataDir = yield* DataDir
          assert.deepStrictEqual([project?.name, project?.key, project?.repo_path, project?.use_worktrees], ["Demo", "DEMO", `${dataDir.root}/demo`, false])
          assert.strictEqual(yield* (yield* FileSystem.FileSystem).readFileString(`${dataDir.root}/demo/README.md`), DEMO_README)
          if (project === undefined) return
          const tasks = yield* (yield* TaskRepo).list({ _tag: "ByProject", project_id: project.id })
          const statuses = tasks.toSorted((a, b) => a.key.localeCompare(b.key)).map((t) => `${t.key}:${t.status}`)
          const want =
            "DEMO-1:todo DEMO-10:in_review DEMO-11:in_review DEMO-2:todo DEMO-3:in_progress DEMO-4:needs_attention DEMO-5:in_review DEMO-6:done DEMO-7:backlog DEMO-8:done DEMO-9:in_review"
          assert.deepStrictEqual(statuses, want.split(" "))
          const working = tasks.find((t) => t.title === "Something being worked on")
          assert.deepStrictEqual(
            [working?.todos.length, working?.todos, working?.todos[2]],
            [7, DEMO_TODOS, { text: "Show it on the task's card", status: "in_progress" }],
          )
          assert.strictEqual(
            tasks.find((t) => t.title === "Shipped last week")?.done_at,
            DateTime.formatIso(DateTime.subtract(yield* DateTime.now, { days: 7 })),
          )
          const documents = yield* TaskDocuments
          for (const [title, label] of [
            ["How a task moves across the board", "diagram"],
            ["Plan a dark mode for the demo site", "plan"],
            ["A release notes card", "artifact"],
          ] as const) {
            const t = tasks.find((x) => x.title === title)
            assert.deepStrictEqual(t?.labels, [label])
            if (t === undefined) continue
            assert.notStrictEqual(t.document_at, null)
            const doc = yield* documents.get(t.id)
            assert.deepStrictEqual([doc.label, doc.version, doc.versions.map((v) => v.open)], [label, 1, [false]])
          }
          assert.include((yield* documents.get(TaskId.make(tasks.find((x) => x.labels.includes("plan"))?.id ?? ""))).content ?? "", "<ia-question")
          const scratch = (yield* (yield* TaskRepo).list({ _tag: "Projectless", profile_id: profile.id })).map((t) => [t.key, t.title])
          assert.deepStrictEqual(scratch, [["S-1", "Try a scratch task"]])
          yield* seedDemo
          assert.deepStrictEqual([(yield* (yield* Profiles).list).length, (yield* (yield* TaskRepo).all).length], [1, 12])
        }).pipe(Effect.scoped, Effect.provide(TestBoard({ demo: true }))),
        Effect.gen(function* () {
          const profiles = yield* Profiles
          assert.deepStrictEqual(yield* profiles.list, [])
          yield* profiles.create({ name: "me" })
          yield* seedDemo
          assert.deepStrictEqual([(yield* profiles.list).map((p) => p.name), yield* (yield* TaskRepo).all], [["me"], []])
        }).pipe(Effect.scoped, Effect.provide(TestBoard())),
      ],
      { concurrency: 1, discard: true },
    ),
  )
})
