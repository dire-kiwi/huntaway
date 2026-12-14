import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema } from "effect"
import {
  applyTaskDelta,
  BoardMessage,
  CompactTask,
  compactTask,
  diffTask,
  expandTask,
  ProfileId,
  ProjectId,
  TASK_DEFAULTS,
  Task as TaskSchema,
  TaskDelta as TaskDeltaSchema,
  TaskId,
  Timestamp,
} from "../src/index.ts"
import type { CompactBoardSnapshot, Task, TaskDelta } from "../src/index.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const LATER = Timestamp.make("2026-11-12T00:05:00.000Z")

const baseTask = (over: Partial<Task> = {}): Task => ({
  ...TASK_DEFAULTS,
  id: TaskId.make("t-1"),
  profile_id: ProfileId.make("p-1"),
  project_id: ProjectId.make("proj-1"),
  kind: "task",
  number: 1,
  key: "WEB-1",
  position: 1,
  title: "Initial title",
  status: "todo",
  cost_usd: 0,
  last_activity_at: AT,
  created_at: AT,
  updated_at: AT,
  ...over,
})

describe("taskWire (HE-159)", () => {
  it("compactTask omits default fields and expandTask restores the exact task", () => {
    const plain = baseTask()
    const compact = compactTask(plain)
    assert.deepStrictEqual(Object.keys(compact).toSorted(), [
      "cost_usd",
      "created_at",
      "id",
      "key",
      "kind",
      "last_activity_at",
      "number",
      "position",
      "profile_id",
      "project_id",
      "status",
      "title",
      "updated_at",
    ])
    assert.deepStrictEqual(expandTask(compact), plain)

    const rich = baseTask({
      description: "Full spec",
      starred: true,
      settled_at: AT,
      running: true,
      use_worktree: true,
      worktree_state: "ready",
      todos: [{ text: "Step 1", status: "in_progress" }],
      auto_allow: ["Read"],
      detail_omitted: true,
    })
    const richCompact = compactTask(rich)
    assert.strictEqual(richCompact.starred, true)
    assert.strictEqual(richCompact.settled_at, AT)
    assert.strictEqual(richCompact.detail_omitted, true)
    assert.deepStrictEqual(expandTask(richCompact), rich)
  })

  it("covers every Task field in CompactTask and TaskDelta", () => {
    const taskKeys = Object.keys(TaskSchema.fields)
    const compactKeys = new Set(Object.keys(CompactTask.fields))
    const deltaKeys = new Set(Object.keys(TaskDeltaSchema.fields))
    assert.deepStrictEqual(
      taskKeys.filter((k) => !compactKeys.has(k)),
      [],
    )
    assert.deepStrictEqual(
      taskKeys.filter((k) => k !== "id" && !deltaKeys.has(k)),
      [],
    )
  })

  it("diffTask produces only changed fields and applyTaskDelta reconstructs next", () => {
    const before = baseTask({ description: "Long markdown description", starred: false, detail_omitted: true })
    assert.isNull(diffTask(before, before))

    const after = baseTask({ description: "Long markdown description", starred: true, settled_at: LATER, status: "in_progress", updated_at: LATER })
    const delta = diffTask(before, after)
    assert.isNotNull(delta)
    const expected: TaskDelta = { status: "in_progress", starred: true, settled_at: LATER, updated_at: LATER, detail_omitted: false }
    assert.deepStrictEqual(delta, expected)
    assert.deepStrictEqual(applyTaskDelta(before, delta), after)

    const unsettled = baseTask({ description: "Long markdown description", starred: true, settled_at: null, status: "in_progress", updated_at: LATER })
    const unsettleDelta = diffTask(after, unsettled)
    assert.deepStrictEqual(unsettleDelta, { settled_at: null })
    assert.deepStrictEqual(applyTaskDelta(after, unsettleDelta ?? {}), unsettled)
  })

  it.effect("BoardMessage decodes CompactBoardSnapshot and TaskPatched via Schema", () =>
    Effect.gen(function* () {
      const decode = Schema.decodeUnknownEffect(BoardMessage)
      const compactSnap: CompactBoardSnapshot = {
        type: "snapshot",
        compact: true,
        seq: 7,
        profiles: [],
        configs: [],
        projects: [],
        archived_projects: [],
        tasks: [compactTask(baseTask())],
        pens: [],
        settings: {
          default_model: null,
          default_effort: null,
          default_permission_mode: null,
          scratch_host: null,
          terminal_tools: [],
          public_url: null,
          release_prereleases: false,
          settings_sync: false,
          experiments: [],
        },
        usage: [],
        approvals: [],
      }
      const decodedSnap = yield* decode(compactSnap)
      assert.strictEqual(decodedSnap.type, "snapshot")
      assert.isTrue("compact" in decodedSnap && decodedSnap.compact)
      const decodedPatch = yield* decode({ type: "task_patch", id: "t-1", patch: { starred: true, updated_at: LATER }, seq: 8 })
      assert.strictEqual(decodedPatch.type, "task_patch")
    }),
  )
})
