import { clsx } from "clsx"
import { Exit } from "effect"
import { Loader2 } from "lucide-react"
import { Fragment, type ComponentProps, type ReactNode } from "react"
import { exitError } from "../../state/mutation"
import { WindowControlsSpace } from "../layout/WindowControls"
import { Button, Field, Help, Input, MenuButton, ModalFooter, Select, Textarea } from "../ui"

export const selectClass = "h-8 w-full rounded-md border border-line bg-panel px-2 text-[13px] outline-none focus:border-accent/60"

export const rejectExit = <A, E>(exit: Exit.Exit<A, E>, fallback = "Stopped."): Promise<A> =>
  Exit.isSuccess(exit) ? Promise.resolve(exit.value) : Promise.reject(new Error(exitError(exit) ?? fallback))

export const rejectVoid = (exit: Exit.Exit<unknown, unknown>): Promise<void> => rejectExit(exit).then(() => undefined)

export const hostNameOf = (hosts: ReadonlyArray<{ id: string; name: string }>, id: string): string => hosts.find((h) => h.id === id)?.name ?? id.slice(0, 8)

export function ErrBox({ error, mono, className }: { error: string | null | undefined; mono?: boolean | undefined; className?: string | undefined }) {
  if (!error) return null
  return (
    <div className={clsx("rounded bg-red-500/10 p-2 whitespace-pre-wrap text-red-300", mono ? "font-mono text-[11.5px]" : "text-[12px]", className)}>
      {error}
    </div>
  )
}

export function TextField({
  label,
  hint,
  help,
  onValue,
  ...rest
}: Omit<ComponentProps<typeof Input>, "onChange"> & {
  label: string
  hint?: ReactNode | undefined
  help?: ReactNode | undefined
  onValue: (v: string) => void
}) {
  return (
    <Field label={label} hint={hint} help={help}>
      <Input {...rest} onChange={(e) => onValue(e.target.value)} />
    </Field>
  )
}

export function AreaField({
  label,
  hint,
  help,
  onValue,
  ...rest
}: Omit<ComponentProps<typeof Textarea>, "onChange"> & {
  label: string
  hint?: ReactNode | undefined
  help?: ReactNode | undefined
  onValue: (v: string) => void
}) {
  return (
    <Field label={label} hint={hint} help={help}>
      <Textarea {...rest} onChange={(e) => onValue(e.target.value)} />
    </Field>
  )
}

export function SelectOpts(p: {
  value: string | number
  onChange: (v: string) => void
  options: ReadonlyArray<readonly [string, string]>
  className?: string | undefined
  disabled?: boolean | undefined
  "aria-label"?: string | undefined
  title?: string | undefined
}) {
  return (
    <Select className={p.className ?? selectClass} value={p.value} onChange={p.onChange} disabled={p.disabled} aria-label={p["aria-label"]} title={p.title}>
      {p.options.map(([v, l]) => (
        <option key={v} value={v}>
          {l}
        </option>
      ))}
    </Select>
  )
}

export function SelectField(p: {
  label: string
  hint?: ReactNode | undefined
  help?: ReactNode | undefined
  value: string | number
  onChange: (v: string) => void
  options: ReadonlyArray<readonly [string, string]>
  className?: string | undefined
  disabled?: boolean | undefined
  "aria-label"?: string | undefined
}) {
  return (
    <Field label={p.label} hint={p.hint} help={p.help}>
      <SelectOpts value={p.value} onChange={p.onChange} options={p.options} className={p.className} disabled={p.disabled} aria-label={p["aria-label"]} />
    </Field>
  )
}

export function Segmented<T extends string>(p: {
  value: T
  onChange: (v: T) => void
  options: ReadonlyArray<readonly [T, string]>
  className?: string | undefined
  btnClass?: string | undefined
}) {
  return (
    <div className={clsx("inline-flex rounded-md border border-line bg-panel p-0.5", p.className)}>
      {p.options.map(([v, l]) => (
        <button
          key={v}
          type="button"
          onClick={() => p.onChange(v)}
          className={clsx("rounded px-2.5 py-1 text-[12px]", p.btnClass, p.value === v ? "bg-raised text-fg" : "text-muted hover:text-fg")}
        >
          {l}
        </button>
      ))}
    </div>
  )
}

export function PanelHeading(p: {
  title: string
  description?: ReactNode | undefined
  help?: ReactNode | undefined
  small?: boolean | undefined
  children?: ReactNode | undefined
}) {
  return (
    <div className="space-y-1">
      <div className="flex min-h-7 flex-wrap items-center gap-x-3 gap-y-2">
        <div className="flex items-center gap-1.5">
          <h2 className={clsx("font-semibold", p.small ? "text-[13px]" : "text-[15px]")}>{p.title}</h2>
          {p.help && <Help label={p.title}>{p.help}</Help>}
        </div>
        {p.children && <div className="ml-auto flex flex-wrap justify-end gap-2">{p.children}</div>}
      </div>
      {p.description && <p className="text-[12.5px] text-faint">{p.description}</p>}
    </div>
  )
}

export function Group(p: { title: string; help?: ReactNode; children: ReactNode }) {
  return (
    <section className="space-y-5 border-t border-line pt-5">
      <div className="flex items-center gap-1.5">
        <h3 className="text-[13px] font-semibold text-fg">{p.title}</h3>
        {p.help && <Help label={p.title}>{p.help}</Help>}
      </div>
      {p.children}
    </section>
  )
}

export interface SettingsTabItem {
  id: string
  label: string
  icon: ReactNode
  badge?: boolean | undefined
}

export function SettingsShell(p: {
  header: ReactNode
  navLabel: string
  tabPrefix: string
  groups: ReadonlyArray<ReadonlyArray<SettingsTabItem>>
  currentId: string
  onSelect: (id: string) => void
  panelClassName?: string
  footer?: ReactNode
  children: ReactNode
}) {
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        {p.header}
        <WindowControlsSpace side="right" className="-mr-5" />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex max-w-4xl flex-col gap-6 p-6 narrow:gap-4 narrow:p-4 md:flex-row md:gap-10">
          <nav
            role="tablist"
            aria-label={p.navLabel}
            aria-orientation="vertical"
            className="flex shrink-0 gap-0.5 overflow-x-auto md:sticky md:top-6 md:w-48 md:flex-col md:self-start"
          >
            {p.groups.map((group, i) => (
              <Fragment key={group[0]?.id}>
                {i > 0 && <span aria-hidden className="mx-1.5 w-px shrink-0 self-stretch bg-line md:mx-2.5 md:my-2 md:h-px md:w-auto" />}
                {group.map((t) => {
                  const active = t.id === p.currentId
                  return (
                    <button
                      key={t.id}
                      type="button"
                      role="tab"
                      id={`${p.tabPrefix}-tab-${t.id}`}
                      aria-selected={active}
                      aria-controls={`${p.tabPrefix}-tab-panel`}
                      onClick={() => p.onSelect(t.id)}
                      className={clsx(
                        "flex shrink-0 items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[13px]",
                        active ? "bg-raised text-fg" : "text-muted hover:bg-white/[0.04] hover:text-fg",
                      )}
                    >
                      <span className={active ? "text-accent" : "text-faint"}>{t.icon}</span>
                      <span className="flex-1 whitespace-nowrap">{t.label}</span>
                      {t.badge && <span className="h-1.5 w-1.5 rounded-full bg-accent" title="Unsaved changes" aria-label="Unsaved changes" />}
                    </button>
                  )
                })}
              </Fragment>
            ))}
          </nav>
          <div
            id={`${p.tabPrefix}-tab-panel`}
            role="tabpanel"
            aria-labelledby={`${p.tabPrefix}-tab-${p.currentId}`}
            className={clsx("min-w-0 flex-1", p.panelClassName)}
          >
            {p.children}
          </div>
        </div>
      </div>
      {p.footer}
    </div>
  )
}

export function MissingHosts({ hosts, onAdd }: { hosts: ReadonlyArray<{ id: string; name: string }>; onAdd: (hostId: string) => void }) {
  if (!hosts.length) return null
  return (
    <div className="flex flex-wrap items-center gap-2 border-t border-line px-4 py-2 text-[11.5px] text-faint">
      Not set up on:
      {hosts.map((h) => (
        <button key={h.id} className="text-accent hover:underline" onClick={() => onAdd(h.id)}>
          {h.name}
        </button>
      ))}
    </div>
  )
}

export function SaveFooter(p: {
  error?: string | null
  left?: ReactNode
  onCancel: () => void
  cancelDisabled?: boolean
  submitLabel: ReactNode
  busy?: boolean
  spin?: boolean
  disabled?: boolean
  onSubmit: () => void
  className?: string
}) {
  return (
    <ModalFooter className={p.className ?? "space-y-3"}>
      {p.error && <div className="text-xs text-red-400">{p.error}</div>}
      <div className="flex items-center justify-end gap-2">
        {p.left}
        <Button variant="ghost" onClick={p.onCancel} disabled={p.cancelDisabled}>
          Cancel
        </Button>
        <Button variant="primary" disabled={p.disabled ?? p.busy} onClick={p.onSubmit}>
          {p.spin && p.busy && <Loader2 size={13} className="animate-spin" />} {p.submitLabel}
        </Button>
      </div>
    </ModalFooter>
  )
}
