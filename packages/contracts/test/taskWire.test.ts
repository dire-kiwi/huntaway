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
  Task as TaskSchema,
  TaskDelta as TaskDeltaSchema,
  TaskId,
  Timestamp,
} from "../src/index.ts"
import type { CompactBoardSnapshot, Task, TaskDelta } from "../src/index.ts"

const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const LATER = Timestamp.make("2026-11-12T00:05:00.000Z")

const baseTask = (over: Partial<Task> = {}): Task => ({
  id: TaskId.make("t-1"),
  profile_id: ProfileId.make("p-1"),
  project_id: ProjectId.make("proj-1"),
  kind: "task",
  parent_id: null,
  task_type: null,
  labels: [],
  group_name: null,
  number: 1,
  key: "WEB-1",
  pen_id: null,
  fanout_id: null,
  created_by: null,
  lead_id: null,
  learning_subject_id: null,
  assistant_project_id: null,
  position: 1,
  work_dir: null,
  title: "Initial title",
  title_pinned: false,
  description: "",
  status: "todo",
  resolution: null,
  done_at: null,
  attention_reason: null,
  starred: false,
  remind_at: null,
  reminder: null,
  preview_url: null,
  pr_url: null,
  pr_checks: null,
  external_links: [],
  todos: [],
  tracked: [],
  context: null,
  document_at: null,
  cost_usd: 0,
  last_activity_at: AT,
  created_at: AT,
  updated_at: AT,
  use_worktree: false,
  worktree_path: null,
  worktree_state: "none",
  worktree_error: null,
  branch: null,
  base_branch: null,
  set_branch: null,
  start_from: null,
  merges_into: null,
  carries: null,
  restack: null,
  github_stack: null,
  stack_title: null,
  stack_description: null,
  stack_pinned: false,
  stack_run: null,
  merging: false,
  remerge: false,
  merge_approval: null,
  depends_on: [],
  waiting: false,
  session_id: null,
  running: false,
  run_started_at: null,
  steerable: false,
  limit_reset_at: null,
  model_fallback: null,
  agent_wait: null,
  background_work: null,
  servers: [],
  queued_message: null,
  steering: [],
  model: null,
  effort: null,
  permission_mode: null,
  output_style: null,
  claude_config_id: null,
  auto_allow: [],
  review: null,
  review_unread: false,
  settled_at: null,
  summaries: [],
  rewind: null,
  ...over,
})

describe("taskWire (HE-159)", () => {
  it("compactTask omits default fields and expandTask restores the exact task", () => {
    const plain = baseTask()
    const compact = compactTask(plain)
    // Only required core fields plus non-default `project_id` are present.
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
