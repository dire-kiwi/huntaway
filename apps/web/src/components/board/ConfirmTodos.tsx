import { useCallback, useState } from "react"
import { heldTodos, STATUSES, taskKey, type HostTask as Task } from "@huntaway/client"
import type { Status, TaskPatch, Todo as TaskTodo } from "@huntaway/contracts"
import { Button, Modal, ModalFooter } from "../ui"

export type TaskUpdateOptions = Pick<TaskPatch, "todos_override">

export function useConfirmTodos() {
  const [asking, setAsking] = useState<{ task: Task; status: Status; items: ReadonlyArray<TaskTodo>; answer: (go: boolean) => void } | null>(null)
  const confirmTodos = useCallback((task: Task, status: Status): Promise<TaskUpdateOptions | null> => {
    const items = heldTodos(task, status)
    if (!items.length) return Promise.resolve({})
    const { promise, resolve: answer } = Promise.withResolvers<boolean>()
    setAsking((before) => {
      before?.answer(false)
      return { task, status, items, answer }
    })
    return promise.then((go) => (go ? { todos_override: true } : null))
  }, [])
  const close = (go: boolean) => {
    asking?.answer(go)
    setAsking(null)
  }
  const dialog = asking && (
    <Modal title="The todo list isn't complete" onClose={() => close(false)} onSubmit={() => close(true)} width="max-w-md">
      <div className="space-y-4 text-[13px]">
        <p className="text-muted">
          <span className="text-fg">
            {taskKey(asking.task)} {asking.task.title}
          </span>{" "}
          stays In progress until its agent's todo list is complete.{" "}
          {asking.items.length === 1 ? "This item isn't" : `These ${asking.items.length} items aren't`} done:
        </p>
        <ul className="space-y-1">
          {withKeys(asking.items).map(({ item: t, key: itemKey }) => (
            <li key={itemKey} className="flex gap-2">
              <span className={t.status === "in_progress" ? "text-fg" : "text-muted"}>{t.status === "in_progress" ? "◐" : "○"}</span>
              <span className="min-w-0 break-words">{t.text}</span>
            </li>
          ))}
        </ul>
        <p className="text-muted">
          Its agent can finish{" "}
          {asking.items.length === 1 ? "it, or drop it from its list if it no longer applies" : "them, or drop them from its list if they no longer apply"}. You
          can move it to {STATUSES.find((s) => s.id === asking.status)?.label ?? asking.status} anyway.
        </p>
        <ModalFooter className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => close(false)}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => close(true)}>
            Move anyway
          </Button>
        </ModalFooter>
      </div>
    </Modal>
  )
  return { confirmTodos, dialog }
}

export function withKeys(items: ReadonlyArray<TaskTodo>): Array<{ item: TaskTodo; key: string }> {
  const seen = new Map<string, number>()
  return items.map((item) => {
    const n = (seen.get(item.text) ?? 0) + 1
    seen.set(item.text, n)
    return { item, key: n > 1 ? `${item.text}#${n}` : item.text }
  })
}
