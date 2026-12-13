import { Exit } from "effect"
import { useCallback, useState } from "react"
import { callRpc, taskKey, type HostTask as Task } from "@huntaway/client"
import type { Resolution } from "@huntaway/contracts"
import { useAction } from "../../state/mutation"
import { useProject } from "../boardHelpers"
import { Button, Modal, ModalFooter, prLabel, RESOLUTION_LABELS } from "../ui"
import { keyList, openIncomingNow } from "./MergesInto"
import { openLevelsNow } from "./StackedOn"

export function useConfirmDone() {
  const [asking, setAsking] = useState<{ task: Task; resolution: Resolution; incoming: Task[]; levels: Task[]; answer: (go: boolean) => void } | null>(null)
  const [, check] = useAction()
  const confirmDone = useCallback(
    (task: Task, resolution: Resolution = "done"): Promise<boolean> => {
      if (task.status === "done") return Promise.resolve(true)
      const incoming = openIncomingNow(task.id)
      const levels = openLevelsNow(task.id)
      const ask = () => {
        const { promise, resolve: answer } = Promise.withResolvers<boolean>()
        setAsking((before) => {
          before?.answer(false)
          return { task, resolution, incoming, levels, answer }
        })
        return promise
      }
      if (resolution !== "done") return incoming.length || levels.length ? ask() : Promise.resolve(true)
      if (task.kind !== "task" || !task.project_id || task.task_type) return Promise.resolve(true)
      return check(callRpc(task.host_id, "tasks.unmerged", { id: task.id })).then((exit) => (Exit.isSuccess(exit) && exit.value.unmerged ? ask() : true))
    },
    [check],
  )
  const close = (go: boolean) => {
    asking?.answer(go)
    setAsking(null)
  }
  return { confirmDone, dialog: asking && <ConfirmDoneModal {...asking} onClose={() => close(false)} onConfirm={() => close(true)} /> }
}

function ConfirmDoneModal({
  task,
  resolution,
  incoming,
  levels,
  onClose,
  onConfirm,
}: {
  task: Task
  resolution: Resolution
  incoming: Task[]
  levels: Task[]
  onClose: () => void
  onConfirm: () => void
}) {
  const project = useProject(task.project_id)
  const done = resolution === "done"
  const base = task.base_branch || project?.base_branch || "its base branch"
  const label = RESOLUTION_LABELS[resolution].toLowerCase()
  const waitMsg = (list: Task[], verb: [string, string]) =>
    `${keyList(list, project)} ${list.length === 1 ? verb[0] : verb[1]} it: ${list.length === 1 ? "its merge waits" : "their merges wait"}, and you'll be asked where ${list.length === 1 ? "it goes" : "they go"} now (where it was going, one of them in its place, or closed too).`
  return (
    <Modal title={done ? "Move to Done without merging?" : `Complete as ${label}?`} onClose={onClose} onSubmit={onConfirm} width="max-w-md">
      <div className="space-y-4 text-[13px]">
        <p className="text-muted">
          <span className="text-fg">
            {taskKey(task)} {task.title}
          </span>{" "}
          {done ? (
            <>
              has work that isn't merged into {base}
              {task.pr_url && <> (its pull request {prLabel(task.pr_url)} isn't merged)</>}. Moving it to Done doesn't merge it: Ready for merge has its agent
              do that. Its branch and worktree are kept.
            </>
          ) : (
            "is closed without being merged."
          )}
        </p>
        {incoming.length > 0 && (
          <p className="text-amber-200/90">
            {done
              ? `${keyList(incoming, project)} ${incoming.length === 1 ? "merges" : "merge"} into it: ${incoming.length === 1 ? "it merges" : "they merge"} into ${base} instead.`
              : waitMsg(incoming, ["merges into", "merge into"])}
          </p>
        )}
        {levels.length > 0 && (
          <p className="text-amber-200/90">
            {done
              ? `${keyList(levels, project)} ${levels.length === 1 ? "lands" : "land"} after it: the board restacks ${levels.length === 1 ? "it" : "them"} onto ${base} as if it were merged, without its commits.`
              : waitMsg(levels, ["lands after", "land after"])}
          </p>
        )}
        <ModalFooter className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" onClick={onConfirm}>
            {done ? "Move to Done" : `Complete as ${label}`}
          </Button>
        </ModalFooter>
      </div>
    </Modal>
  )
}
