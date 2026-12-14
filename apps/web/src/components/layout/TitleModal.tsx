import { Effect, Exit } from "effect"
import { type AtomRegistry } from "effect/reactivity"
import { useState, type FormEvent, type ReactNode } from "react"
import { mutate, type HostTask as Task } from "@huntaway/client"
import { useAction } from "../../state/mutation"
import { Button, Input, Modal, ModalFooter, type MenuItem } from "../ui"

export const titleItem = (onPick: () => void, divider = false): MenuItem => ({ label: "Set title…", divider, onSelect: onPick })

export function PromptModal<E>({
  title,
  initial,
  placeholder,
  ariaLabel,
  maxLength,
  selectOnFocus,
  note,
  errorPrefix,
  submitLabel = "Save",
  width = "max-w-sm",
  onSave,
  onClose,
}: {
  title: string
  initial: string
  placeholder?: string | undefined
  ariaLabel?: string | undefined
  maxLength?: number | undefined
  selectOnFocus?: boolean | undefined
  note?: ReactNode | undefined
  errorPrefix?: string | undefined
  submitLabel?: string | undefined
  width?: "max-w-sm" | "max-w-md" | undefined
  onSave: (value: string) => Effect.Effect<void, E, AtomRegistry.AtomRegistry>
  onClose: () => void
}) {
  const [value, setValue] = useState(initial)
  const [{ busy, error }, run] = useAction()
  const err = error === null ? null : errorPrefix ? `${errorPrefix}${error}` : error
  const submit = (e?: FormEvent) => {
    e?.preventDefault()
    const trimmed = value.trim()
    if (!trimmed || busy) return
    void run(onSave(trimmed)).then((exit) => {
      if (Exit.isSuccess(exit)) onClose()
    })
  }
  return (
    <Modal title={title} onClose={onClose} onSubmit={() => submit()} width={width}>
      <form onSubmit={(e) => submit(e)} className="space-y-3">
        <Input
          autoFocus
          value={value}
          placeholder={placeholder}
          aria-label={ariaLabel}
          maxLength={maxLength}
          onChange={(e) => setValue(e.target.value)}
          onFocus={selectOnFocus ? (e) => e.currentTarget.select() : undefined}
        />
        {note && <div className="text-[12px] text-faint">{note}</div>}
        <ModalFooter className="space-y-3">
          {err && <div className="text-xs text-red-400">{err}</div>}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={busy || !value.trim()}>
              {submitLabel}
            </Button>
          </div>
        </ModalFooter>
      </form>
    </Modal>
  )
}

export function TitleModal({ task, onClose }: { task: Task; onClose: () => void }) {
  return (
    <PromptModal
      title="Set title"
      initial={task.title}
      ariaLabel="Title"
      selectOnFocus
      width="max-w-md"
      note="A title set by hand stays as it is, rather than following your messages."
      errorPrefix="Couldn't rename the task: "
      onClose={onClose}
      onSave={(trimmed) =>
        trimmed === task.title ? Effect.void : mutate("tasks.update", task.host_id, { id: task.id, patch: { title: trimmed } }).pipe(Effect.asVoid)
      }
    />
  )
}
