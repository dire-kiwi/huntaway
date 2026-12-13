import { RegistryContext, useAtomRefresh, useAtomSet, useAtomValue } from "@effect/atom-react"
import { olderPage, reloadThread, threadAtom, threadPreviewAtom, type ThreadRef, type ThreadView } from "@huntaway/client"
import { useCallback, useContext, useEffect, useState } from "react"
import { itemModel } from "./itemModel"
import type { ThreadModel } from "./threadModel"

const EMPTY = { items: [], requests: [] }
type RefTask = { readonly host_id: string; readonly id: string }

export const threadRef = (task: RefTask): ThreadRef => ({ host_id: task.host_id, task_id: task.id })
export const useThreadView = (task: RefTask): ThreadView => useAtomValue(threadAtom(threadRef(task)))
export const useThreadModel = (task: RefTask & { readonly running: boolean }): ThreadModel =>
  itemModel(task.id, useThreadView(task).snap ?? EMPTY, task.running)

export function useLoadOlder(task: RefTask): () => Promise<void> {
  const load = useAtomSet(olderPage(threadRef(task)), { mode: "promise" })
  return useCallback(() => load(undefined), [load])
}

export const useReloadThread = (task: RefTask): (() => void) => useAtomRefresh(reloadThread(threadRef(task)))

export function usePreviewText(task: RefTask): string | undefined {
  const registry = useContext(RegistryContext)
  const atom = threadPreviewAtom(threadRef(task))
  const [text, setText] = useState(() => registry.get(atom)?.text)
  useEffect(() => {
    let frame: number | null = null
    const take = () => {
      frame = null
      setText(registry.get(atom)?.text)
    }
    const cancel = registry.subscribe(atom, () => (frame ??= requestAnimationFrame(take)), { immediate: true })
    return () => {
      cancel()
      if (frame !== null) cancelAnimationFrame(frame)
    }
  }, [registry, atom])
  return text
}
