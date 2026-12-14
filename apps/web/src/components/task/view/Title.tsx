import type { HostTask as Task } from "@huntaway/client"
import { Exit } from "effect"
import { Pin } from "lucide-react"
import { useState } from "react"
import { exitError, useMutation } from "../../../state/mutation"
import { Button, ErrorBox, Input } from "../../ui"
import { Section } from "./details/Section"

export function TitleEditor({ task, onError }: { task: Task; onError: (err: string | null) => void }) {
  const [editing, setEditing] = useState(false)
  const [v, setV] = useState(task.title)
  const [, update] = useMutation("tasks.update")
  if (!editing)
    return (
      <>
        <h1
          onDoubleClick={() => {
            setV(task.title)
            setEditing(true)
          }}
          className="no-drag min-w-0 truncate text-[13.5px] font-medium"
          title="Double-click to rename"
        >
          {task.title}
        </h1>
        {task.title_pinned && (
          <button
            className="no-drag -ml-1 shrink-0 rounded p-0.5 text-faint hover:bg-raised hover:text-fg"
            title="Renamed by hand, so it keeps this title. Click to let the title follow your messages again."
            aria-label="Unpin title"
            onClick={() => {
              onError(null)
              void update(task.host_id, { id: task.id, patch: { title_pinned: false } }).then((exit) => {
                const why = exitError(exit)
                if (why !== null) onError(`Couldn't unpin the title: ${why}`)
              })
            }}
          >
            <Pin size={12} />
          </button>
        )}
      </>
    )
  const save = () => {
    setEditing(false)
    if (!v.trim() || v === task.title) return
    onError(null)
    void update(task.host_id, { id: task.id, patch: { title: v.trim() } }).then((exit) => {
      const why = exitError(exit)
      if (why === null) return
      setV(v)
      setEditing(true)
      onError(`Couldn't rename the task: ${why}`)
    })
  }
  return (
    <Input
      autoFocus
      value={v}
      onChange={(e) => setV(e.target.value)}
      onBlur={save}
      onKeyDown={(e) => {
        if (e.key === "Enter") save()
        if (e.key === "Escape") setEditing(false)
      }}
      className="no-drag h-7 max-w-md"
    />
  )
}

export function TitleSection({ task }: { task: Task }) {
  const [editing, setEditing] = useState(false)
  const [v, setV] = useState(task.title)
  const [{ busy }, update] = useMutation("tasks.update")
  const [err, setErr] = useState<string | null>(null)
  const save = () => {
    const typed = v.trim()
    if (!typed || busy) return
    if (typed === task.title) return setEditing(false)
    setErr(null)
    void update(task.host_id, { id: task.id, patch: { title: typed } }).then((exit) => {
      const why = exitError(exit)
      if (Exit.isSuccess(exit)) setEditing(false)
      else if (why !== null) setErr(`Couldn't rename the task: ${why}`)
    })
  }
  return (
    <Section
      title="Title"
      right={
        !editing && (
          <button
            className="text-[11.5px] text-faint hover:text-fg"
            aria-label="Edit title"
            onClick={() => {
              setV(task.title)
              setErr(null)
              setEditing(true)
            }}
          >
            Edit
          </button>
        )
      }
    >
      {editing ? (
        <div className="space-y-2" data-draft={v !== task.title || undefined}>
          <Input
            autoFocus
            aria-label="Title"
            value={v}
            onChange={(e) => setV(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault()
                save()
              }
              if (e.key === "Escape") {
                e.stopPropagation()
                setEditing(false)
              }
            }}
          />
          {err && <ErrorBox>{err}</ErrorBox>}
          <div className="flex justify-end gap-2">
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setErr(null)
                setEditing(false)
              }}
            >
              Cancel
            </Button>
            <Button size="sm" variant="primary" disabled={busy || !v.trim()} onClick={save}>
              Save
            </Button>
          </div>
        </div>
      ) : (
        <>
          <div className="text-[13px] break-words text-fg">{task.title}</div>
          {task.title_pinned && (
            <div className="mt-1.5 flex items-center gap-1.5 text-[11.5px] text-faint">
              <Pin size={11} className="shrink-0" />
              <span className="min-w-0 flex-1">Set by hand, so it doesn't follow your messages.</span>
              <button
                className="shrink-0 hover:text-fg"
                onClick={() => {
                  setErr(null)
                  void update(task.host_id, { id: task.id, patch: { title_pinned: false } }).then((exit) => {
                    const why = exitError(exit)
                    if (why !== null) setErr(`Couldn't unpin the title: ${why}`)
                  })
                }}
              >
                Unpin
              </button>
            </div>
          )}
          {err && <ErrorBox className="mt-2">{err}</ErrorBox>}
        </>
      )}
    </Section>
  )
}
