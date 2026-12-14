import { clsx } from "clsx"
import { Exit } from "effect"
import { Loader2, X } from "lucide-react"
import { createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode } from "react"
import { errorText, exitError } from "../../state/mutation"
import { Button, IconButton, isSubmitShortcut } from "./controls"

const FOCUSABLE =
  "a[href], button:not([disabled]), input:not([disabled]):not([type=hidden]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex='-1'])"

const focusables = (el: HTMLElement) => [...el.querySelectorAll<HTMLElement>(FOCUSABLE)].filter((f) => !f.hidden && f.getClientRects().length > 0)
const topModal = (el: HTMLElement) => [...document.querySelectorAll("[data-modal]")].at(-1) === el.parentElement
const InModal = createContext(false)

export function ModalFooter({ className, children }: { className?: string | undefined; children: ReactNode }) {
  const inModal = useContext(InModal)
  return (
    <div className={clsx(inModal && "sticky bottom-0 -mx-4 -mt-3 -mb-4 bg-panel px-4 pt-3 pb-4 narrow:-mx-3 narrow:-mb-3 narrow:px-3 narrow:pb-3", className)}>
      {children}
    </div>
  )
}

export function Modal({
  title,
  onClose,
  onSubmit,
  children,
  width = "max-w-lg",
}: {
  title: ReactNode
  onClose: () => void
  onSubmit?: (() => void) | undefined
  children: ReactNode
  width?: string | undefined
}) {
  const box = useRef<HTMLDivElement>(null)
  const titleId = useId()
  const onCloseRef = useRef(onClose)
  const onSubmitRef = useRef(onSubmit)
  useEffect(() => {
    onCloseRef.current = onClose
    onSubmitRef.current = onSubmit
  })
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (box.current && !topModal(box.current)) return
      if (e.key === "Escape" && !e.defaultPrevented) {
        e.preventDefault()
        onCloseRef.current()
      } else if (onSubmitRef.current && isSubmitShortcut(e)) {
        e.preventDefault()
        onSubmitRef.current()
      } else if (e.key === "Tab" && box.current) {
        const all = focusables(box.current)
        const at = document.activeElement
        if (!all.length) return
        const wraps = !box.current.contains(at) || (e.shiftKey ? at === all[0] || at === box.current : at === all.at(-1))
        if (!wraps) return
        e.preventDefault()
        ;(e.shiftKey ? all.at(-1) : all[0])?.focus()
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])
  const [before] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null))
  useEffect(() => {
    const el = box.current
    if (el && !el.contains(document.activeElement)) el.focus()
    return () => {
      if (before?.isConnected && (!document.activeElement || document.activeElement === document.body || el?.contains(document.activeElement))) before.focus()
    }
  }, [before])
  const pressed = useRef(false)
  const initial = useRef(new WeakMap<Element, string>())
  const hasDraft = () => {
    const el = box.current
    if (!el) return false
    if (el.querySelector("[data-draft]")) return true
    return [...el.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("textarea, input")].some((f) => {
      const was = initial.current.get(f)
      return was !== undefined && f.value !== was
    })
  }
  return (
    <div
      data-modal
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 p-4 pt-[10vh] backdrop-blur-[2px] narrow:overflow-y-auto narrow:p-2 narrow:pt-[max(0.5rem,env(safe-area-inset-top))]"
      onMouseDown={(e) => (pressed.current = e.target === e.currentTarget && e.button === 0)}
      onClick={(e) => {
        const close = pressed.current && e.target === e.currentTarget && !hasDraft()
        pressed.current = false
        if (close) onClose()
      }}
    >
      <div
        ref={box}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className={clsx(
          "flex max-h-full w-full flex-col overflow-hidden rounded-xl border border-line bg-panel shadow-2xl shadow-black/50 outline-none",
          width,
        )}
        onMouseDown={(e) => e.stopPropagation()}
        onFocus={(e) => {
          const f = e.target
          if ((f instanceof HTMLInputElement || f instanceof HTMLTextAreaElement) && !initial.current.has(f)) initial.current.set(f, f.value)
        }}
      >
        <div className="flex shrink-0 items-center justify-between border-b border-line px-4 py-3">
          <div id={titleId} className="text-[14px] font-semibold">
            {title}
          </div>
          <IconButton onClick={onClose} title="Close" aria-label="Close" className="narrow:-mr-1">
            <X size={15} />
          </IconButton>
        </div>
        <div className="min-h-0 overflow-y-auto">
          <div className="p-4 narrow:p-3">
            <InModal.Provider value={true}>{children}</InModal.Provider>
          </div>
        </div>
      </div>
    </div>
  )
}

export function ErrorBox({ children, className }: { children: ReactNode; className?: string | undefined }) {
  return <div className={clsx("rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300", className)}>{children}</div>
}

export function ErrorBanner({ children, className }: { children: ReactNode; className?: string | undefined }) {
  if (!children) return null
  return <div className={clsx("rounded-md border border-red-500/25 bg-red-500/10 px-3 py-2 text-[12px] text-red-300", className)}>{children}</div>
}

export function EmptyBox({ children, className }: { children: ReactNode; className?: string | undefined }) {
  return <div className={clsx("rounded-lg border border-dashed border-line p-6 text-center text-[12.5px] text-muted", className)}>{children}</div>
}

export type ConfirmProps = {
  title: ReactNode
  body: ReactNode
  action: ReactNode
  danger?: boolean | undefined
  onConfirm: () => unknown
  width?: string | undefined
}

export function ConfirmModal({ title, body, action, danger, onConfirm, onClose, width = "max-w-md" }: ConfirmProps & { onClose: () => void }) {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const confirm = () => {
    if (busy) return
    setBusy(true)
    setError(null)
    void Promise.resolve()
      .then(onConfirm)
      .then(
        (done: unknown) => (Exit.isExit(done) ? exitError(done) : null),
        (e: unknown) => errorText(e),
      )
      .then((failed) => {
        setBusy(false)
        if (failed === null) onClose()
        else setError(failed)
      })
  }
  return (
    <Modal title={title} onClose={onClose} onSubmit={confirm} width={width}>
      <div className="space-y-4 text-[13px]">
        <div className="space-y-3 text-muted">{body}</div>
        <ModalFooter className="space-y-3">
          {error && <ErrorBox>{error}</ErrorBox>}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button type="button" variant={danger ? "danger" : "primary"} disabled={busy} onClick={confirm}>
              {busy && <Loader2 size={13} className="animate-spin" />} {action}
            </Button>
          </div>
        </ModalFooter>
      </div>
    </Modal>
  )
}

export function useConfirm() {
  const [asking, setAsking] = useState<ConfirmProps | null>(null)
  const ask = useCallback((props: ConfirmProps) => setAsking(props), [])
  return { ask, dialog: asking && <ConfirmModal {...asking} onClose={() => setAsking(null)} /> }
}
