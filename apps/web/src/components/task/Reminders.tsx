import { isSettled, saveMarks as saveTaskMarks, type HostTask as Task } from "@huntaway/client"
import type { TaskPatch } from "@huntaway/contracts"
import { clsx } from "clsx"
import { Cause, Exit } from "effect"
import { Bell, BellRing, Check, RotateCcw, Star } from "lucide-react"
import { useEffect, useState, type FormEvent, type MouseEvent } from "react"
import { nowMillis, useNow } from "../../state/clock"
import { runExit, useAction } from "../../state/mutation"
import { after } from "../../state/timers"
import { Button, ContextMenu, errorText, IconButton, Input, Modal, ModalFooter, Wide, type MenuItem } from "../ui"
import { isoOf, localeString, millisOf } from "../ui/dates"
import { fromLocalInput, isDue, nextDue, reminderLabel, reminderPresets, toLocalInput } from "../ui/reminders"

export const useCanMark = (task: Task | undefined) => !!task
type Marks = Pick<TaskPatch, "starred" | "remind_at" | "reminder" | "settled">

export function saveMarks(task: Task, patch: Marks): Promise<void> {
  return runExit(saveTaskMarks(task, patch)).then((exit) => (Exit.isSuccess(exit) ? undefined : Promise.reject(Cause.squash(exit.cause))))
}

const catchMark = (task: Task, patch: Marks, onError: (msg: string) => void) => void saveMarks(task, patch).catch((e: unknown) => onError(errorText(e)))

export function useReminderClock(tasks: ReadonlyArray<Task>) {
  const ticked = useNow(tasks.some((t) => t.remind_at) ? 30_000 : 86_400_000)
  const [woke, setWoke] = useState(0)
  const now = Math.max(ticked, woke)
  const next = nextDue(tasks, now)
  const soon = next === null || next > 60_000 ? null : now + next
  useEffect(() => (soon === null ? undefined : after(Math.max(0, soon - nowMillis()) + 50, () => setWoke(nowMillis()))), [soon])
  return now
}

export function reminderItems(task: Task, onPick: () => void, onError: (msg: string) => void, divider = false): MenuItem[] {
  return [
    ...reminderPresets(nowMillis()).map((p, i) => ({
      label: `Remind me ${p.label.charAt(0).toLowerCase()}${p.label.slice(1)}`,
      divider: divider && i === 0,
      onSelect: () => catchMark(task, { remind_at: isoOf(p.at) }, onError),
    })),
    { label: "Remind me at…", onSelect: onPick },
    ...(task.remind_at ? [{ label: "Clear reminder", onSelect: () => catchMark(task, { remind_at: null }, onError) }] : []),
  ]
}

export function reminderMenu(task: Task, onPick: () => void, onError: (msg: string) => void, divider = false): MenuItem {
  return {
    label: "Remind me",
    divider,
    checked: !!task.remind_at,
    items: [
      ...reminderPresets(nowMillis()).map((p) => ({ label: p.label, onSelect: () => catchMark(task, { remind_at: isoOf(p.at) }, onError) })),
      { label: "At…", onSelect: onPick },
      ...(task.remind_at ? [{ label: "Clear reminder", divider: true, onSelect: () => catchMark(task, { remind_at: null }, onError) }] : []),
    ],
  }
}

export const starItem = (task: Task, onError: (msg: string) => void, divider = false): MenuItem => ({
  label: task.starred ? "Unstar" : "Star",
  divider,
  onSelect: () => catchMark(task, { starred: !task.starred }, onError),
})

export const settleItem = (task: Task, onError: (msg: string) => void, divider = false, onChanged?: (settled: boolean) => void): MenuItem => {
  const settled = isSettled(task)
  return {
    label: settled ? "Move back to inbox" : "Settle",
    divider,
    onSelect: () => {
      onChanged?.(!settled)
      catchMark(task, { settled: !settled }, onError)
    },
  }
}

export function ReminderModal({ task, onClose }: { task: Task; onClose: () => void }) {
  const [at, setAt] = useState(() => toLocalInput(task.remind_at ? millisOf(task.remind_at) : (reminderPresets(nowMillis())[2]?.at ?? nowMillis())))
  const [note, setNote] = useState(task.reminder ?? "")
  const [{ busy, error: err }, run] = useAction()
  const when = fromLocalInput(at)
  const save = (e?: FormEvent) => {
    e?.preventDefault()
    if (!when || busy) return
    void run(saveTaskMarks(task, { remind_at: when, reminder: note.trim() || null })).then((exit) => {
      if (Exit.isSuccess(exit)) onClose()
    })
  }
  return (
    <Modal title={`Remind me about “${task.title}”`} onClose={onClose} onSubmit={() => save()} width="max-w-sm">
      <form onSubmit={(e) => save(e)} className="space-y-3">
        <Input autoFocus type="datetime-local" aria-label="Remind me at" value={at} onChange={(e) => setAt(e.target.value)} />
        <Input value={note} placeholder="What for (optional)" aria-label="What for" maxLength={500} onChange={(e) => setNote(e.target.value)} />
        <ModalFooter className="space-y-3">
          {err && <div className="text-xs text-red-400">{err}</div>}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={busy || !when}>
              Set reminder
            </Button>
          </div>
        </ModalFooter>
      </form>
    </Modal>
  )
}

export function StarButton({ task, onError }: { task: Task; onError: (msg: string) => void }) {
  return (
    <IconButton
      className={clsx("h-7 w-7", task.starred && "text-amber-300 hover:text-amber-200")}
      title={task.starred ? "Unstar" : "Star (lists it in the sidebar)"}
      aria-pressed={task.starred}
      onClick={() => catchMark(task, { starred: !task.starred }, onError)}
    >
      <Star size={14} fill={task.starred ? "currentColor" : "none"} />
    </IconButton>
  )
}

export function SettleButton({
  task,
  onError,
  onChanged,
}: {
  task: Task
  onError: (msg: string) => void
  onChanged?: ((settled: boolean) => void) | undefined
}) {
  const settled = isSettled(task)
  return (
    <Button
      size="sm"
      className={clsx(settled && "border-st-done/35 bg-st-done/[0.08] text-st-done hover:bg-st-done/15")}
      title={
        settled
          ? "Settled in the thread inbox (kanban status unchanged). Click to move back to inbox"
          : "Settle thread out of the inbox without changing its kanban status"
      }
      aria-pressed={settled}
      onClick={() => {
        onChanged?.(!settled)
        catchMark(task, { settled: !settled }, onError)
      }}
    >
      {settled ? <RotateCcw size={12} /> : <Check size={12} />}
      <span>{settled ? "Unsettle" : "Settle"}</span>
    </Button>
  )
}

export function ReminderButton({ task, onError }: { task: Task; onError: (msg: string) => void }) {
  const now = useReminderClock([task])
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null)
  const [picking, setPicking] = useState(false)
  const due = isDue(task, now)
  const open = (e: MouseEvent) => {
    const r = e.currentTarget.getBoundingClientRect()
    setMenu({ x: r.left, y: r.bottom + 4 })
  }
  return (
    <>
      {task.remind_at ? (
        <Button
          size="sm"
          className={clsx(due && "border-st-attention/40 text-amber-300")}
          title={`Reminder: ${localeString(task.remind_at)}${task.reminder ? ` · ${task.reminder}` : ""}`}
          onClick={open}
        >
          {due ? <BellRing size={12} /> : <Bell size={12} />} {reminderLabel(task.remind_at, now)}
        </Button>
      ) : (
        <IconButton className="h-7 w-7" title="Remind me about this later" onClick={open}>
          <Bell size={14} />
        </IconButton>
      )}
      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          title={task.reminder ?? (task.remind_at ? `Reminder: ${localeString(task.remind_at)}` : undefined)}
          items={reminderItems(task, () => setPicking(true), onError)}
          onClose={() => setMenu(null)}
        />
      )}
      {picking && <ReminderModal task={task} onClose={() => setPicking(false)} />}
    </>
  )
}

export function TaskMarks({ task, compact }: { task: Task; compact?: boolean | undefined }) {
  const now = useReminderClock(task.remind_at ? [task] : [])
  return (
    <>
      {task.starred && (
        <span className="flex shrink-0 text-amber-300" title="Starred">
          <Star size={11} fill="currentColor" aria-label="Starred" />
        </span>
      )}
      {task.remind_at && (
        <span
          className={clsx("flex shrink-0 items-center gap-1 whitespace-nowrap", isDue(task, now) ? "text-amber-300" : "text-muted")}
          title={`Reminder: ${reminderLabel(task.remind_at, now)}, ${localeString(task.remind_at)}${task.reminder ? ` · ${task.reminder}` : ""}`}
        >
          {isDue(task, now) ? <BellRing size={11} /> : <Bell size={11} />}{" "}
          {compact ? <Wide>{reminderLabel(task.remind_at, now)}</Wide> : reminderLabel(task.remind_at, now)}
        </span>
      )}
    </>
  )
}
