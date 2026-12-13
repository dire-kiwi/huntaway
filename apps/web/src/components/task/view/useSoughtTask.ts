import { useAtomValue } from "@effect/atom-react"
import { query, type HostTask as Task, type QueryResult } from "@huntaway/client"
import { HostId, TaskId } from "@huntaway/contracts"
import { AsyncResult, Atom } from "effect/reactivity"
import { useMemo } from "react"
import { useBoard } from "../../../state/board"
import { resultError, resultValue } from "../../ui"

interface Sought {
  readonly task: Task | undefined
  readonly seeking: boolean
}

const NOT_SOUGHT: Atom.Atom<Sought> = Atom.make({ task: undefined, seeking: false })
const NO_DETAIL: Atom.Atom<QueryResult<"tasks.get">> = Atom.make<QueryResult<"tasks.get">>(AsyncResult.initial())

const soughtAtom = Atom.family((key: string) =>
  Atom.make((get): Sought => {
    const [taskId = "", ...hosts] = key.split("\n")
    const answers = hosts.map((host) => {
      const result = get(query("tasks.get", host, { id: TaskId.make(taskId) }))
      return { host, task: resultValue(result), failed: resultError(result) !== null }
    })
    if (answers.some((a) => a.task === undefined && !a.failed)) return { task: undefined, seeking: true }
    const found = answers.find((a) => a.task !== undefined)
    return { task: found?.task === undefined ? undefined : { ...found.task, host_id: HostId.make(found.host) }, seeking: false }
  }),
)

export function useSoughtTask(taskId: string, onBoard: boolean): Sought {
  const loaded = useBoard((s) => s.loaded)
  const hosts = useBoard((s) =>
    s.hosts
      .filter((h) => h.connected)
      .map((h) => h.id)
      .join("\n"),
  )
  const sought = useAtomValue(onBoard || !loaded ? NOT_SOUGHT : soughtAtom(hosts === "" ? taskId : `${taskId}\n${hosts}`))
  return { task: onBoard ? undefined : sought.task, seeking: !onBoard && loaded && sought.seeking }
}

export function useHydratedTask(boardTask: Task | undefined): Task | undefined {
  const needsDetail = boardTask?.detail_omitted === true
  const result = useAtomValue(needsDetail ? query("tasks.get", boardTask.host_id, { id: boardTask.id }) : NO_DETAIL)
  const detail = resultValue(result)
  const failed = resultError(result) !== null
  return useMemo(() => {
    if (!boardTask || !needsDetail) return boardTask
    if (detail !== undefined) {
      const { detail_omitted: _omitted, ...rest } = boardTask
      return { ...rest, review: detail.review, summaries: detail.summaries }
    }
    if (failed) {
      const { detail_omitted: _omitted, ...rest } = boardTask
      return rest
    }
    return boardTask
  }, [boardTask, needsDetail, detail, failed])
}
