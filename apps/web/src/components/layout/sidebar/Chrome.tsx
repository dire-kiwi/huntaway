import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { Blocks, Bot, ChartColumn, CircleHelp, GraduationCap, Inbox, Kanban, X } from "lucide-react"
import type { MouseEvent, ReactNode } from "react"
import { experimentsAtom, isProfileAssistant } from "@huntaway/client"
import type { Status } from "@huntaway/contracts"
import { useDrawer } from "../../../narrow"
import type { Route } from "../../../router"
import { useBoard } from "../../../state/board"
import type { LayoutMode } from "../../../state/prefs"
import { navigate } from "../../../state/route"
import { ProfileAvatar } from "../../board/Board"
import { usePlugins } from "../../plugins/usePlugins"
import { unavailableNote, useAssistantHome } from "../../task/assistant"
import { IconButton, RunningDot, StatusBar, type MenuItem } from "../../ui"
import { WindowControlsSpace } from "../WindowControls"
import { newWindowItems } from "./sidebarState"

export function NavItem({
  active,
  current,
  onClick,
  onContextMenu,
  icon,
  children,
  right,
  className,
  title,
  expanded,
}: {
  active: boolean
  current?: boolean | undefined
  title?: string | undefined
  expanded?: boolean | undefined
  onClick: () => void
  onContextMenu?: ((e: MouseEvent) => void) | undefined
  icon: ReactNode
  children: ReactNode
  right?: ReactNode | undefined
  className?: string | undefined
}) {
  return (
    <button
      onClick={onClick}
      onContextMenu={onContextMenu}
      title={title}
      aria-expanded={expanded}
      aria-current={current || undefined}
      className={clsx(
        "flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-[13px] narrow:h-10",
        active || current ? "text-fg" : "text-muted hover:text-fg",
        active ? "bg-raised" : "hover:bg-white/[0.04]",
        current && "relative before:absolute before:inset-y-1.5 before:left-0 before:w-0.5 before:rounded-full before:bg-accent",
        className,
      )}
    >
      <span className="shrink-0">{icon}</span>
      <span className="min-w-0 flex-1 truncate text-left">{children}</span>
      {right}
    </button>
  )
}

const BADGE_TONE = { attention: "bg-st-attention/20 text-amber-300", review: "bg-st-review/20 text-violet-300", muted: "bg-white/10 text-muted" }

export function Badge({ n, tone = "attention", title }: { n: number; tone?: keyof typeof BADGE_TONE | undefined; title?: string | undefined }) {
  if (!n) return null
  return (
    <span title={title} className={clsx("min-w-[18px] rounded-full px-1.5 text-center text-[10.5px] leading-[18px] font-semibold", BADGE_TONE[tone])}>
      {n}
    </span>
  )
}

export type Stats = { attention: number; running: number; ready: number }

export function Counts({ attention, ready }: Pick<Stats, "attention" | "ready">) {
  return (
    <>
      <Badge n={ready} tone="review" title={`${ready} in review and ready to check`} />
      <Badge n={attention} title={`${attention} need${attention === 1 ? "s" : ""} attention`} />
    </>
  )
}

export function SidebarHeader({
  connected,
  drawer,
  right,
  compact = false,
}: {
  connected: boolean
  drawer?: boolean | undefined
  right?: ReactNode | undefined
  compact?: boolean | undefined
}) {
  return (
    <div className={clsx("drag flex h-12 shrink-0 items-center gap-2", compact ? "px-3.5" : "px-4")}>
      {!drawer && <WindowControlsSpace side="left" className={compact ? "-ml-3.5" : "-ml-4"} />}
      <img src="/icon.svg" className="h-5 w-5" alt="" />
      <span className="text-[13.5px] font-semibold tracking-tight">Huntaway</span>
      <span
        title={connected ? "Connected" : "Reconnecting…"}
        className={clsx("h-1.5 w-1.5 rounded-full", !right && "ml-auto", connected ? "bg-emerald-400" : "bg-red-400 animate-pulse-dot")}
      />
      {(right || drawer) && (
        <div className={clsx("no-drag flex items-center gap-1", right && "ml-auto")}>
          {right}
          {drawer && (
            <IconButton className={compact ? "-mr-1.5" : "-mr-2"} title="Close the menu" onClick={() => useDrawer.getState().setOpen(false)}>
              <X size={18} />
            </IconButton>
          )}
        </div>
      )}
    </div>
  )
}

export function LayoutModeToggle({
  mode,
  onChange,
  inboxCount,
  attentionCount,
}: {
  mode: LayoutMode
  onChange: (next: LayoutMode) => void
  inboxCount: number
  attentionCount: number
}) {
  return (
    <div role="group" aria-label="Workspace view" className="grid grid-cols-2 gap-0.5 rounded-lg border border-line bg-bg/60 p-0.5">
      <button
        type="button"
        aria-pressed={mode === "threads"}
        title="Thread-first inbox sidebar"
        onClick={() => onChange("threads")}
        className={clsx(
          "flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors",
          mode === "threads" ? "bg-raised text-fg shadow-xs" : "text-muted hover:text-fg",
        )}
      >
        <Inbox size={13} className="shrink-0" />
        <span>Threads</span>
        {inboxCount > 0 && (
          <span
            className={clsx(
              "rounded-full px-1.5 py-0.5 text-[10px] leading-none font-semibold tabular-nums",
              attentionCount > 0 ? "bg-st-attention/20 text-amber-300" : mode === "threads" ? "bg-white/10 text-fg" : "bg-white/[0.06] text-muted",
            )}
          >
            {inboxCount}
          </span>
        )}
      </button>
      <button
        type="button"
        aria-pressed={mode === "kanban"}
        title="Kanban board view"
        onClick={() => onChange("kanban")}
        className={clsx(
          "flex h-7 items-center justify-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors",
          mode === "kanban" ? "bg-raised text-fg shadow-xs" : "text-muted hover:text-fg",
        )}
      >
        <Kanban size={13} className="shrink-0" />
        <span>Kanban</span>
      </button>
    </div>
  )
}

export function AssistantEntry({ route, profile }: { route: Route; profile: string }) {
  const home = useAssistantHome(profile)
  const task = useBoard((s) =>
    home?.profileId ? Object.values(s.tasks).find((t) => isProfileAssistant(t) && t.host_id === home.hostId && t.profile_id === home.profileId) : undefined,
  )
  const hostName = useBoard((s) => s.hosts.find((h) => h.id === home?.hostId)?.name ?? "its host")
  if (!home) return null
  return (
    <nav aria-label="Assistant">
      <NavItem
        active={route.name === "assistant" && route.profile === profile}
        onClick={() => navigate({ name: "assistant", profile })}
        title={
          home.unavailable ? unavailableNote(profile, hostName, home.unavailable) : `${profile}'s assistant: a lasting conversation, outside every project`
        }
        icon={<Bot size={15} />}
        right={
          <span className="flex items-center gap-1.5">
            {home.unavailable && (
              <span className="h-1.5 w-1.5 rounded-full bg-red-400" aria-label={home.unavailable === "offline" ? "Offline" : "Unavailable"} />
            )}
            {task?.running ? <RunningDot /> : null}
            <Badge n={task?.status === "needs_attention" ? 1 : 0} title="Needs attention" />
          </span>
        }
      >
        Assistant
      </NavItem>
    </nav>
  )
}

export function LearnEntry({ route, profile }: { route: Route; profile: string | undefined }) {
  const on = useAtomValue(experimentsAtom, (e) => e.includes("learning"))
  if (!on || profile === undefined) return null
  return (
    <NavItem
      active={route.name === "profileLearn" && route.profile === profile}
      onClick={() => navigate({ name: "profileLearn", profile })}
      title={`${profile}'s subjects, in every project`}
      icon={<GraduationCap size={15} />}
    >
      Learn
    </NavItem>
  )
}

export function PluginEntries({ route }: { route: Route }) {
  const host = useBoard((s) => s.localHostId)
  const pages = usePlugins(host).filter((p) => p.nav !== null && p.error === null)
  if (!pages.length) return null
  return (
    <nav aria-label="Plugins" className="space-y-0.5">
      {pages.map((p) => (
        <NavItem
          key={p.id}
          active={route.name === "plugin" && route.plugin === p.id}
          onClick={() => navigate({ name: "plugin", plugin: p.id, path: "" })}
          title={p.description ?? p.name}
          icon={<Blocks size={15} />}
        >
          {p.nav?.title ?? p.name}
        </NavItem>
      ))}
    </nav>
  )
}

export function ProfileNav({
  route,
  names,
  active,
  switchTo,
  byProfile,
  setMenu,
}: {
  route: Route
  names: string[]
  active: string | undefined
  switchTo: (name: string) => void
  byProfile: Record<string, Partial<Record<Status, number>>>
  setMenu: (menu: { x: number; y: number; title: string; items: MenuItem[] }) => void
}) {
  return (
    <nav className="space-y-0.5 px-2" aria-label="Profiles">
      {names.map((name) => (
        <NavItem
          key={name}
          active={route.name === "profile" && route.profile === name}
          current={names.length > 1 && name === active}
          onClick={() => switchTo(name)}
          onContextMenu={(e) => {
            const items = newWindowItems({ name: "profile", profile: name })
            if (!items.length) return
            e.preventDefault()
            setMenu({ x: e.clientX, y: e.clientY, title: name, items })
          }}
          title={
            names.length > 1 && name === active
              ? `All of ${name}'s tasks. The sidebar lists ${name}'s projects`
              : names.length > 1
                ? `Switch to ${name}, back on the page you were on there last`
                : `All of ${name}'s tasks`
          }
          icon={<ProfileAvatar name={name} muted={names.length > 1 && name !== active} />}
          right={<StatusBar counts={byProfile[name] ?? {}} />}
        >
          {name}
        </NavItem>
      ))}
      <NavItem active={route.name === "analytics"} onClick={() => navigate({ name: "analytics" })} icon={<ChartColumn size={15} />}>
        Analytics
      </NavItem>
      <NavItem active={route.name === "guide"} onClick={() => navigate({ name: "guide" })} icon={<CircleHelp size={15} />} title="How the board works">
        Guide
      </NavItem>
    </nav>
  )
}
