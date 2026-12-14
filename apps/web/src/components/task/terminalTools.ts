import { useAtom } from "@effect/atom-react"
import { BrowserKeyValueStore } from "@effect/platform-browser"
import { callRpc } from "@huntaway/client"
import { TaskId } from "@huntaway/contracts"
import { Effect, Schedule, Schema } from "effect"
import { Atom } from "effect/reactivity"
import { useCallback } from "react"
import { registry } from "../../state/registry"

const OpenTool = Schema.Struct({ hostId: Schema.String, taskId: Schema.String, toolId: Schema.String })
export type OpenTool = typeof OpenTool.Type

const same = (a: OpenTool, b: OpenTool) => a.hostId === b.hostId && a.taskId === b.taskId && a.toolId === b.toolId

const openToolsAtom = Atom.kvs({
  runtime: Atom.runtime(BrowserKeyValueStore.layerSessionStorage),
  key: "ia.openTools",
  schema: Schema.Array(OpenTool),
  defaultValue: (): ReadonlyArray<OpenTool> => [],
})

export function useOpenTools() {
  const [open, setOpen] = useAtom(openToolsAtom)
  const openTool = useCallback((t: OpenTool) => setOpen((cur) => (cur.some((o) => same(o, t)) ? cur : [...cur, t])), [setOpen])
  const closeTool = useCallback((t: OpenTool) => setOpen((cur) => cur.filter((o) => !same(o, t))), [setOpen])
  return { open, openTool, closeTool }
}

const keepaliveAtom = Atom.make((get) =>
  Effect.suspend(() =>
    Effect.forEach(
      get.once(openToolsAtom),
      (t) => callRpc(t.hostId, "terminal.keepalive", { task_id: TaskId.make(t.taskId), tool: t.toolId }).pipe(Effect.ignore),
      { concurrency: "unbounded", discard: true },
    ),
  ).pipe(Effect.repeat(Schedule.spaced("30 seconds")), Effect.asVoid),
)

export const startToolKeepalive = () => void registry.mount(keepaliveAtom)
