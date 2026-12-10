import { isMerged, type HostTask as Task } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { Cause, Exit } from "effect"
import { useState } from "react"
import { parseModal, parsePanel } from "../../../../router"
import { board, deletedTasksAtom, markTaskDeleted } from "../../../../state/board"
import { nowMillis } from "../../../../state/clock"
import { inboxProjectAtom, inboxSortAtom, layoutModeAtom } from "../../../../state/prefs"
import { registry } from "../../../../state/registry"
import { closeTask, closeTaskModal, navigate } from "../../../../state/route"
import { isTagged, useMutation } from "../../../../state/mutation"
import { isGroupTask, profileNameOf, useProject } from "../../../boardHelpers"
import { keyList, useReaching } from "../../../board/MergesInto"
import { useOpenLevels } from "../../../board/StackedOn"
import { nextInboxTaskId, partitionInbox, profileInboxTasks } from "../../../layout/sidebar/inboxModel"
import { ConfirmModal, Toggle } from "../../../ui"
import type { Mode } from "../layout"

// A subproject's tasks were a legacy branch, and are gone.

/** Why a mutation failed, as `ConfirmModal` takes it (a promise that rejects, its dialog showing why), or nothing if it didn't. */
const failure = (exit: Exit.Exit<unknown, unknown>): unknown => (Exit.isFailure(exit) ? Cause.squash(exit.cause) : undefined)
const rejectWith = (why: unknown): Promise<void> => (why === undefined ? Promise.resolve() : Promise.reject(why))

export function TeardownModal({ task, onClose }: { task: Task; onClose: () => void }) {
  const [force, setForce] = useState(false)
  const [deleteBranch, setDeleteBranch] = useState(false)
  const [, teardown] = useMutation("git.teardownWorktree")
  return (
    <ConfirmModal
      title="Tear down worktree"
      width="max-w-lg"
      body={
        <>
          <p>
            Runs the project's teardown script, then removes the worktree directory. The branch <span className="font-mono text-fg">{task.branch}</span> is kept
            unless you delete it, so the agent can pick up where it left off later.
          </p>
          <Toggle checked={force} onChange={setForce} label="Discard uncommitted changes" />
          <Toggle checked={deleteBranch} onChange={setDeleteBranch} label="Also delete the branch" />
        </>
      }
      action="Tear down"
      danger
      onConfirm={() => teardown(task.host_id, { id: TaskId.make(task.id), force, delete_branch: deleteBranch }).then((exit) => rejectWith(failure(exit)))}
      onClose={onClose}
    />
  )
}

/** Deletes `task`, once asked: from its own view (`mode`), or from a board's menu (`board`), which stays where it is. */
export function DeleteTaskModal({
  task,
  mode,
  onClose,
  onDeleted,
}: {
  task: Task
  mode: Mode | "board"
  onClose: () => void
  onDeleted?: (() => void) | undefined
}) {
  const [deleteBranch, setDeleteBranch] = useState(false)
  // The tasks merging into it that aren't done (API 128): their merges wait for you to say where they go.
  const incoming = useReaching(task.id)
  // And the stack levels on it (API 142), unless it's merged (they go where it went).
  const levels = useOpenLevels(task.status === "done" && isMerged(task) ? null : task.id)
  const project = useProject(task.project_id)
  const [, remove] = useMutation("tasks.delete")
  /** Away from the deleted task: to its board, its group or its profile's board on a page of its own. */
  const leave = () => {
    if (onDeleted) {
      if (parseModal(window.location.search) === task.id) closeTaskModal(true)
      onDeleted()
      return
    }
    const pid = task.project_id
    if (mode === "board") {
      // Only what showed it: the dialog or side panel open on it over the board.
      if (parseModal(window.location.search) === task.id) closeTaskModal(true)
      if (parsePanel(window.location.search)?.taskId === task.id) closeTask(true)
    } else if (mode === "modal") closeTaskModal(true)
    else if (mode !== "page") closeTask(true)
    else if (registry.get(layoutModeAtom) === "threads") {
      // In thread-first mode, advance directly to the next active thread (or Inbox Zero) without bouncing through the deleted id.
      const state = board.get()
      const deleted = registry.get(deletedTasksAtom)
      const profile = profileNameOf(state, task)
      const profileIds = new Set(
        profile ? state.profiles.filter((p) => p.name === profile).map((p) => `${p.host_id}:${p.id}`) : [`${task.host_id}:${task.profile_id}`],
      )
      const scoped = profileInboxTasks(
        Object.values(state.tasks).filter((t) => t.id === task.id || !deleted.includes(t.id)),
        profileIds,
      )
      const projectFilter = registry.get(inboxProjectAtom(profile ?? ""))
      const sort = registry.get(inboxSortAtom)
      const buckets = partitionInbox(scoped, {
        now: nowMillis(),
        sort,
        projectFilter,
        search: "",
        projectOf: (t) => state.projects.find((p) => p.host_id === t.host_id && p.id === t.project_id),
      })
      const nextId = nextInboxTaskId(buckets.active, task.id)
      if (nextId !== null && nextId !== task.id) navigate({ name: "task", taskId: nextId }, true)
      else if (profile) navigate({ name: "profile", profile }, true)
    } else if (pid) navigate({ name: "board", projectId: pid }, true)
    else if (isGroupTask(task) && task.group_name) navigate({ name: "group", hostId: task.host_id, group: task.group_name }, true)
    else {
      const profile = profileNameOf(board.get(), task)
      if (profile) navigate({ name: "profile", profile }, true)
    }
  }
  const go = () =>
    remove(task.host_id, { id: TaskId.make(task.id), delete_branch: deleteBranch }).then((exit) => {
      const why = failure(exit)
      // Gone already (deleted from another window, say) is as good as deleted.
      if (why !== undefined && !isTagged(why, "NotFound")) return rejectWith(why)
      markTaskDeleted(task.id)
      leave()
      return rejectWith(undefined)
    })
  return (
    <ConfirmModal
      title="Delete task"
      width="max-w-lg"
      body={
        <>
          <p>This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes.</p>
          {incoming.length > 0 && (
            <p className="text-amber-200/90">
              {keyList(incoming, project)} {incoming.length === 1 ? "merges" : "merge"} into it:{" "}
              {incoming.length === 1 ? "its merge waits" : "their merges wait"}, and you'll be asked where {incoming.length === 1 ? "it goes" : "they go"} now.
            </p>
          )}
          {levels.length > 0 && (
            <p className="text-amber-200/90">
              {keyList(levels, project)} {levels.length === 1 ? "lands" : "land"} after it: {levels.length === 1 ? "its merge waits" : "their merges wait"}, and
              you'll be asked where {levels.length === 1 ? "it goes" : "they go"} now.
            </p>
          )}
          {task.branch && <Toggle checked={deleteBranch} onChange={setDeleteBranch} label={`Also delete branch ${task.branch}`} />}
        </>
      }
      action="Delete"
      danger
      onConfirm={go}
      onClose={onClose}
    />
  )
}
