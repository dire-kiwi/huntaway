import {
  dependencyQueued,
  hostStatuses,
  limitQueued,
  mergeAwaitsApproval,
  mergeQueued,
  outOfUsage,
  rejoinsMerge,
  type HostTask as Task,
} from "@huntaway/client"
import type { Host, Resolution, Status } from "@huntaway/contracts"
import { clsx } from "clsx"
import { useState } from "react"
import { useNow } from "../../../../state/clock"
import { exitError, useMutation } from "../../../../state/mutation"
import { useConfirmDone } from "../../../board/ConfirmDone"
import { useConfirmTodos, type TaskUpdateOptions } from "../../../board/ConfirmTodos"
import { useSetWait } from "../../../board/SetWait"
import { useStackWait } from "../../../board/StackedOn"
import { moveTask, shouldStartOnMove, useProject } from "../../../boardHelpers"
import { ErrorBox, errorText, localeString, RESOLUTION_LABELS, RunningDot, StatusIcon } from "../../../ui"
import { resetsPhrase, resetTime } from "../../../ui/usageConfigs"
import { saveMarks } from "../../Reminders"
import { MoreFixRounds } from "../../Review"
import { useThreadConfig } from "../hooks"
import { Section } from "./Section"

const RESOLUTIONS: ReadonlyArray<Resolution> = ["done", "not_done", "wont_fix"]
const noteCls = "mt-2 rounded-md bg-white/[0.03] px-2.5 py-2 text-[12px] text-muted"

export function StatusSection({ task, host }: { task: Task; host: Host | undefined }) {
  const { confirmDone, dialog: doneDialog } = useConfirmDone()
  const { confirmTodos, dialog: todosDialog } = useConfirmTodos()
  const [err, setErr] = useState<string | null>(null)
  const [, send] = useMutation("tasks.send")
  const [, update] = useMutation("tasks.update")
  const failed = (exit: Parameters<typeof exitError>[0]) => {
    const why = exitError(exit)
    if (why !== null) setErr(why)
  }
  const asked = (status: Status): Promise<TaskUpdateOptions | null> =>
    confirmTodos(task, status).then((anyway) => (anyway && status === "done" ? confirmDone(task).then((ok) => (ok ? anyway : null)) : anyway))
  const setStatus = (status: Status) => {
    setErr(null)
    void asked(status).then((anyway) => {
      if (!anyway) return undefined
      return moveTask(task, { ...anyway, status }).then(
        () => {
          if (shouldStartOnMove(task, status, host)) void send(task.host_id, { id: task.id, text: "" }).then(failed)
        },
        (e: unknown) => setErr(errorText(e)),
      )
    })
  }
  return (
    <Section title="Status">
      <div className="grid grid-cols-1 gap-0.5">
        {hostStatuses(host).map((s) => (
          <button
            key={s.id}
            onClick={() => setStatus(s.id)}
            className={clsx(
              "flex items-center gap-2 rounded-md px-2 py-1.5 text-left text-[12.5px]",
              task.status === s.id ? "bg-raised text-fg" : "text-muted hover:bg-white/[0.03] hover:text-fg",
            )}
          >
            <StatusIcon status={s.id} size={13} /> {s.label}
            {task.status === s.id && task.running && <RunningDot className="ml-auto" />}
          </button>
        ))}
      </div>
      {task.status === "done" && (
        <div className="mt-2 flex items-center gap-2 text-[12px]">
          <span className="text-faint">Resolution</span>
          <div className="ml-auto flex items-center rounded-md border border-line p-0.5">
            {RESOLUTIONS.map((r) => (
              <button
                key={r}
                onClick={() => {
                  setErr(null)
                  void update(task.host_id, { id: task.id, patch: { resolution: r } }).then(failed)
                }}
                className={clsx(
                  "inline-flex h-6 items-center rounded px-2 text-xs font-medium transition-colors",
                  (task.resolution ?? "done") === r ? "bg-raised text-fg" : "text-muted hover:text-fg",
                )}
              >
                {RESOLUTION_LABELS[r]}
              </button>
            ))}
          </div>
        </div>
      )}
      <StatusNotes task={task} />
      {err && <ErrorBox className="mt-2">{err}</ErrorBox>}
      {todosDialog}
      {doneDialog}
    </Section>
  )
}

export function StatusNotes({ task }: { task: Task }) {
  const [err, setErr] = useState<string | null>(null)
  const stackWait = useStackWait(task, useProject(task.project_id))
  const setWait = useSetWait(task)
  return (
    <>
      {mergeQueued(task) && (
        <div className={noteCls}>{stackWait ?? setWait ?? "Queued to merge. Another task in this project is merging; this one starts when it's done."}</div>
      )}
      {mergeAwaitsApproval(task) && (
        <div className={noteCls}>
          {task.running
            ? "The merge waits for your approval. Its agent is summarizing what will be merged; then you're asked to approve or deny it in its thread."
            : "The merge waits for your approval: approve or deny it in its thread. Its agent can't merge until you approve."}
        </div>
      )}
      {rejoinsMerge(task) && (
        <div className={noteCls}>
          Stepped out of the merge queue to make changes, so the tasks behind it could merge. It rejoins the end of the queue when its agent is done, unless you
          move it to another column first.
        </div>
      )}
      {dependencyQueued(task) && <div className={noteCls}>Queued. Its agent starts once the tasks it depends on are merged.</div>}
      {task.attention_reason && <div className="mt-2 rounded-md bg-st-attention/[0.08] px-2.5 py-2 text-[12px] text-amber-200/90">{task.attention_reason}</div>}
      {task.status === "needs_attention" && <MoreFixRounds task={task} className="mt-2" />}
      {task.limit_reset_at && <UsageLimitNoteAt task={task} at={task.limit_reset_at} />}
      {task.remind_at && (
        <div className={clsx(noteCls, "flex items-start gap-2")}>
          <span className="min-w-0 flex-1">
            Reminder {localeString(task.remind_at, { dateStyle: "medium", timeStyle: "short" }, [])}
            {task.reminder && <span className="block text-fg">{task.reminder}</span>}
          </span>
          <button
            className="shrink-0 text-faint hover:text-fg"
            onClick={() => void saveMarks(task, { remind_at: null }).catch((e: unknown) => setErr(errorText(e)))}
          >
            Clear
          </button>
        </div>
      )}
      {err && <ErrorBox className="mt-2">{err}</ErrorBox>}
    </>
  )
}

function UsageLimitNoteAt({ task, at }: { task: Task; at: string }) {
  const { current } = useThreadConfig(task)
  const now = useNow(30_000)
  const name = current?.name ?? "Its config"
  const when = `${resetsPhrase(at, now)} (${resetTime(at)})`
  if (limitQueued(task)) {
    return (
      <div className={noteCls} data-usage-limit="waiting">
        Waiting for {name}'s usage limit to reset: it {when}. Its agent carries on then, with any message you queue.
      </div>
    )
  }
  if (!outOfUsage(task, now)) return null
  return (
    <div className={clsx(noteCls, "flex items-start gap-2")} data-usage-limit="out">
      <span className="min-w-0 flex-1">
        {name} is out of usage; it {when}.{task.merging && " Its merge keeps its place in the merge queue: message its agent once it has reset to carry on."}
      </span>
    </div>
  )
}
