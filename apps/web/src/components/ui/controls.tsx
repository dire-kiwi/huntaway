import { clsx } from "clsx"
import { Menu, X } from "lucide-react"
import type { ButtonHTMLAttributes, ComponentProps, InputHTMLAttributes, KeyboardEvent as ReactKeyboardEvent, ReactNode } from "react"
import { useDrawer, useNarrow } from "../../narrow"
import { Help } from "./Help"

export const selectClass = "h-8 rounded-md border border-line bg-panel px-2.5 text-[13px] text-fg outline-none focus:border-accent/60"
export const selectClassSm = "h-7 rounded-md border border-line bg-panel px-2 text-[12px] text-fg outline-none focus:border-accent/60"

const BTN_VARIANT = {
  primary: "bg-accent-strong text-white hover:bg-accent",
  secondary: "bg-raised text-fg border border-line hover:border-line-strong hover:bg-[#22222c]",
  ghost: "text-muted hover:text-fg hover:bg-white/5",
  danger: "bg-red-500/10 text-red-300 border border-red-500/25 hover:bg-red-500/20",
} as const

export function Button({
  variant = "secondary",
  size = "md",
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: keyof typeof BTN_VARIANT | undefined; size?: "sm" | "md" | undefined }) {
  return (
    <button
      {...props}
      className={clsx(
        "inline-flex items-center justify-center gap-1.5 rounded-md font-medium transition-colors disabled:opacity-50 disabled:pointer-events-none whitespace-nowrap",
        size === "sm" ? "h-7 px-2.5 text-xs narrow:h-9" : "h-8 px-3 text-[13px] narrow:h-10",
        BTN_VARIANT[variant],
        className,
      )}
    />
  )
}

export function IconButton({ className, ...props }: ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      {...props}
      className={clsx(
        "inline-flex h-7 w-7 items-center justify-center rounded-md text-muted hover:text-fg hover:bg-white/5 transition-colors disabled:opacity-40 narrow:h-9 narrow:w-9",
        className,
      )}
    />
  )
}

export function MenuButton() {
  if (!useNarrow()) return null
  return (
    <IconButton className="no-drag -ml-1.5 shrink-0" title="Menu" aria-label="Menu" onClick={() => useDrawer.getState().setOpen(true)}>
      <Menu size={18} />
    </IconButton>
  )
}

const fieldCls =
  "w-full rounded-md border border-line bg-panel px-2.5 text-[13px] text-fg placeholder:text-faint outline-none focus:border-accent/60 focus:ring-2 focus:ring-accent/15"

export function Input({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input {...props} className={clsx("h-8", fieldCls, className)} />
}

export function Textarea({ className, ...props }: ComponentProps<"textarea">) {
  return <textarea {...props} className={clsx("py-2", fieldCls, className)} />
}

export function Field({ label, hint, help, children }: { label: string; hint?: ReactNode | undefined; help?: ReactNode | undefined; children: ReactNode }) {
  if (!help) {
    return (
      <label className="block space-y-1.5">
        <span className="block text-xs font-medium text-muted">{label}</span>
        {children}
        {hint && <span className="block text-xs text-faint">{hint}</span>}
      </label>
    )
  }
  return (
    <div className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-1.5 gap-y-1.5">
      <Help label={label} className="col-start-2 row-start-1 justify-self-start">
        {help}
      </Help>
      <label className="contents">
        <span className="col-start-1 row-start-1 text-xs font-medium text-muted">{label}</span>
        <div className="col-span-2 row-start-2 min-w-0 space-y-1.5">
          {children}
          {hint && <span className="block text-xs text-faint">{hint}</span>}
        </div>
      </label>
    </div>
  )
}

export function Toggle({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label: ReactNode }) {
  return (
    <button type="button" role="switch" aria-checked={checked} onClick={() => onChange(!checked)} className="flex items-center gap-2.5 text-[13px] text-fg">
      <span className={clsx("relative h-4.5 w-8 rounded-full transition-colors", checked ? "bg-accent-strong" : "bg-line-strong")}>
        <span className={clsx("absolute top-0.5 h-3.5 w-3.5 rounded-full bg-white transition-all", checked ? "left-4" : "left-0.5")} />
      </span>
      {label}
    </button>
  )
}

export function ToggleField({ checked, onChange, label, help }: { checked: boolean; onChange: (v: boolean) => void; label: string; help: ReactNode }) {
  return (
    <div className="flex items-center gap-1.5">
      <Toggle checked={checked} onChange={onChange} label={label} />
      <Help label={label}>{help}</Help>
    </div>
  )
}

export const SUBMIT_KEYS = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘↵" : "Ctrl+Enter"

export function isSubmitShortcut(e: KeyboardEvent | ReactKeyboardEvent) {
  const composing = "nativeEvent" in e ? e.nativeEvent.isComposing : e.isComposing
  return e.key === "Enter" && (e.ctrlKey || e.metaKey) && !composing
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="rounded border border-line bg-raised px-1 font-mono text-[10px] text-muted">{children}</kbd>
}

export function OpenLinkBar({ what, url, onDone }: { what: string; url: string; onDone: () => void }) {
  return (
    <div role="alert" className="flex shrink-0 items-center gap-2 bg-amber-500/10 px-3 py-1.5 text-[12px] text-amber-200">
      <span className="shrink-0">The {what} opens a link:</span>
      <code className="min-w-0 flex-1 truncate font-mono text-[11.5px]" title={url}>
        {url}
      </code>
      <Button
        size="sm"
        onClick={() => {
          window.open(url, "_blank", "noopener,noreferrer")
          onDone()
        }}
      >
        Open
      </Button>
      <IconButton title="Don't open it" onClick={onDone}>
        <X size={13} />
      </IconButton>
    </div>
  )
}
