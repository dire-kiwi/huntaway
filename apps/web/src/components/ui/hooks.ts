import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react"
import { errorText } from "../../state/mutation"

export { errorText }

export function useDraft<T>(value: T, hold = false) {
  const [draft, setDraft] = useState(value)
  const [base, setBase] = useState(value)
  if (!Object.is(value, base) && !hold) {
    setBase(value)
    if (Object.is(draft, base)) setDraft(value)
  }
  return { draft, setDraft, dirty: !Object.is(draft, base) }
}

export function useDismiss<T extends HTMLElement>(open: boolean, close: () => void, inside?: RefObject<HTMLElement | null>) {
  const root = useRef<T>(null)
  const latest = useRef(close)
  useLayoutEffect(() => {
    latest.current = close
  })
  useEffect(() => {
    if (!open) return undefined
    const onDown = (e: MouseEvent) => {
      if (!(e.target instanceof Node && (root.current?.contains(e.target) || inside?.current?.contains(e.target)))) latest.current()
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return
      e.preventDefault()
      latest.current()
    }
    document.addEventListener("mousedown", onDown)
    document.addEventListener("keydown", onKey, true)
    return () => {
      document.removeEventListener("mousedown", onDown)
      document.removeEventListener("keydown", onKey, true)
    }
  }, [open, inside])
  return root
}
