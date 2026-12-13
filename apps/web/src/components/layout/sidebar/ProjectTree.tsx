import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { Bot, ChevronRight, EyeOff, Folder, GraduationCap, Pin } from "lucide-react"
import type { Dispatch, MouseEvent, SetStateAction } from "react"
import { assistantProjectOf, experimentsAtom, hostHas, hostHasExperiment, type HostProject as Project } from "@huntaway/client"
import { Capability, type Host } from "@huntaway/contracts"
import { groupKey, groupProjects, hiddenKey, type SidebarEntry } from "../../../projectGroups"
import type { Route } from "../../../router"
import { useBoard } from "../../../state/board"
import { navigate } from "../../../state/route"
import { ProfileAvatar } from "../../board/Board"
import { RunningDot } from "../../ui"
import { Counts, NavItem, type Stats } from "./Chrome"
import type { HostGroup, ProfileOf } from "./sidebarState"

export type RowProps = {
  stats: Record<string, Stats>
  hosts: ReadonlyArray<Host>
  grouped: boolean
  active: string | undefined
  activeProject: string | null | undefined
  learnProject?: string | null | undefined
  assistantProject?: string | null | undefined
  profileOf: ProfileOf
  isPinned: (p: Project) => boolean
  isFavorite: (p: Project) => boolean
  projectMenu: (e: MouseEvent, p: Project) => void
}

const sumStats = (ids: string[], stats: Record<string, Stats>): Stats =>
  ids.reduce(
    (t, id) => ({
      attention: t.attention + (stats[id]?.attention ?? 0),
      running: t.running + (stats[id]?.running ?? 0),
      ready: t.ready + (stats[id]?.ready ?? 0),
    }),
    { attention: 0, running: 0, ready: 0 },
  )

export function ProjectRow({
  p,
  dim = false,
  stats,
  hosts,
  grouped,
  active,
  activeProject,
  learnProject,
  assistantProject,
  profileOf,
  isPinned,
  isFavorite,
  projectMenu,
}: RowProps & { p: Project; dim?: boolean | undefined }) {
  const hostLearns = useBoard((b) => hostHasExperiment(b, p.host_id, "learning"))
  const learning = useAtomValue(experimentsAtom, (on) => on.includes("learning")) && hostLearns
  const s = stats[p.id]
  const owner = profileOf(p)
  const pin = isPinned(p)
  const notes = [
    grouped && isFavorite(p) && `On ${hosts.find((h) => h.id === p.host_id)?.name ?? p.host_id}`,
    dim && `${p.name} is hidden from the sidebar; right-click it to show it again`,
    pin && (owner !== active ? `In ${owner}, pinned to every profile's sidebar` : "Pinned to every profile's sidebar"),
  ].filter(Boolean)
  const learnOpen = learnProject === p.id
  const assistantOpen = assistantProject === p.id
  const assists = hostHas(
    hosts.find((h) => h.id === p.host_id),
    Capability.projectAssistants,
  )
  const assistantState = useBoard((b) => {
    const t = Object.values(b.tasks).find((x) => x.host_id === p.host_id && assistantProjectOf(x) === p.id)
    return t?.status === "needs_attention" ? "attention" : t?.running ? "running" : ""
  })
  return (
    <div className="group flex min-w-0 flex-1 items-center">
      <NavItem
        className={clsx("min-w-0 flex-1", dim && "opacity-60")}
        title={notes.length ? notes.join("\n") : undefined}
        active={activeProject === p.id && !learnOpen && !assistantOpen}
        onClick={() => navigate({ name: "board", projectId: p.id })}
        onContextMenu={(e) => projectMenu(e, p)}
        icon={
          <span className="flex h-4.5 w-7 items-center justify-center rounded bg-white/[0.06] font-mono text-[9.5px] font-semibold text-muted">
            {p.key.slice(0, 3)}
          </span>
        }
        right={
          <span className="flex items-center gap-1.5">
            {s?.running ? <RunningDot /> : null}
            <Counts attention={s?.attention ?? 0} ready={s?.ready ?? 0} />
            {pin && <Pin size={11} className="shrink-0 text-faint" aria-label="Pinned" />}
            {pin && owner && owner !== active && <ProfileAvatar name={owner} muted className="h-4 w-4 text-[9px]" />}
          </span>
        }
      >
        {p.name}
      </NavItem>
      {assists && (
        <button
          type="button"
          title={`${p.name}'s assistant: a lasting conversation about this project, its tasks and its open work${
            assistantState === "attention" ? " (it needs your attention)" : assistantState === "running" ? " (it's working)" : ""
          }`}
          aria-label={`${p.name}'s assistant`}
          aria-current={assistantOpen || undefined}
          onClick={() => navigate({ name: "projectAssistant", projectId: p.id })}
          className={clsx(
            "relative ml-0.5 flex h-8 w-7 shrink-0 items-center justify-center rounded-md narrow:h-10 narrow:opacity-100",
            assistantOpen
              ? "bg-raised text-accent"
              : clsx(
                  "text-faint hover:bg-white/[0.04] hover:text-fg focus-visible:opacity-100",
                  assistantState !== "" ? "opacity-100" : "opacity-0 group-hover:opacity-100",
                ),
          )}
        >
          <Bot size={14} />
          {assistantState === "attention" ? (
            <span className="absolute top-1.5 right-1 h-1.5 w-1.5 rounded-full bg-st-attention" />
          ) : assistantState === "running" ? (
            <span className="absolute top-1.5 right-1 h-1.5 w-1.5 animate-pulse rounded-full bg-accent" />
          ) : null}
        </button>
      )}
      {learning && (
        <button
          type="button"
          title={`Learn: ${p.name}'s subjects`}
          aria-label={`Learn ${p.name}`}
          aria-current={learnOpen || undefined}
          onClick={() => navigate({ name: "learn", projectId: p.id })}
          className={clsx(
            "ml-0.5 flex h-8 w-7 shrink-0 items-center justify-center rounded-md narrow:h-10 narrow:opacity-100",
            learnOpen ? "bg-raised text-accent" : "text-faint opacity-0 group-hover:opacity-100 hover:bg-white/[0.04] hover:text-fg focus-visible:opacity-100",
          )}
        >
          <GraduationCap size={14} />
        </button>
      )}
    </div>
  )
}

function ProjectGroup({
  entry,
  route,
  list,
  all,
  collapsed,
  setCollapsedGroup,
  groupMenu,
  row,
}: {
  entry: Extract<SidebarEntry, { kind: "group" }>
  route: Route
  list: ReadonlyArray<Project>
  all: ReadonlyArray<Project>
  collapsed: Set<string>
  setCollapsedGroup: (key: string, on: boolean) => void
  groupMenu: (e: MouseEvent, name: string, list: ReadonlyArray<Project>, listed: ReadonlyArray<Project>) => void
  row: RowProps
}) {
  const key = groupKey(entry.hostId, entry.name)
  const open = !collapsed.has(key)
  const empty = !entry.projects.length
  const total = sumStats([...entry.projects.map((p) => p.id), `g:${key}`], row.stats)
  const onGroup = route.name === "group" && route.hostId === entry.hostId && route.group === entry.name
  const hidesActive = !open && entry.projects.some((p) => p.id === row.activeProject)
  return (
    <div className="flex">
      <div className="min-w-0 flex-1">
        <div
          className={clsx(
            "flex h-8 items-center rounded-md text-[13px] narrow:h-10",
            onGroup || hidesActive ? "bg-raised text-fg" : "text-muted hover:bg-white/[0.04] hover:text-fg",
          )}
          onContextMenu={(e) => groupMenu(e, entry.name, groupProjects(all, entry.hostId, entry.name), groupProjects(list, entry.hostId, entry.name))}
        >
          {empty ? (
            <span className="w-6 shrink-0 narrow:w-8" />
          ) : (
            <button
              aria-expanded={open}
              aria-label={`${open ? "Collapse" : "Expand"} ${entry.name}`}
              title={open ? "Collapse" : "Expand"}
              onClick={() => setCollapsedGroup(key, open)}
              className="flex h-8 w-6 shrink-0 items-center justify-center rounded-l-md text-faint hover:text-fg narrow:h-10 narrow:w-8"
            >
              <ChevronRight size={13} className={clsx("transition-transform", open && "rotate-90")} />
            </button>
          )}
          <button
            onClick={() => navigate({ name: "group", hostId: entry.hostId, group: entry.name })}
            title={`All of ${entry.name}'s tasks`}
            className="flex h-8 min-w-0 flex-1 items-center gap-2 pr-2.5 text-left narrow:h-10"
          >
            <Folder size={14} className="shrink-0" />
            <span className="min-w-0 flex-1 truncate">{entry.name}</span>
            {(!open || empty) && (
              <span className="flex items-center gap-1.5">
                {total.running ? <RunningDot /> : null}
                <Counts attention={total.attention} ready={total.ready} />
              </span>
            )}
          </button>
        </div>
        {open && !empty && (
          <div role="group" aria-label={entry.name} className="ml-3 space-y-0.5 border-l border-line pl-1">
            {entry.projects.map((p) => (
              <div key={p.id} className="flex">
                <ProjectRow p={p} {...row} />
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  )
}

export function HostProjects({
  group: { host, projects: list, all, entries, orphans },
  route,
  hidden,
  showHidden,
  setShowHidden,
  collapsed,
  setCollapsedGroup,
  groupMenu,
  row,
}: {
  group: HostGroup
  route: Route
  hidden: Set<string>
  showHidden: Set<string>
  setShowHidden: Dispatch<SetStateAction<Set<string>>>
  collapsed: Set<string>
  setCollapsedGroup: (key: string, on: boolean) => void
  groupMenu: (e: MouseEvent, name: string, list: ReadonlyArray<Project>, listed: ReadonlyArray<Project>) => void
  row: RowProps
}) {
  const { stats, grouped, active, activeProject } = row
  const off = list.filter((p) => hidden.has(hiddenKey(p)))
  const hiddenOpen = showHidden.has(host.id)
  const hiddenTotal = off.length
    ? sumStats(
        off.map((p) => p.id),
        stats,
      )
    : null
  return (
    <div className={clsx(grouped && "pb-2")}>
      {grouped && (
        <button
          onClick={() => navigate({ name: "host", hostId: host.id })}
          title={`Configure ${host.name}`}
          className="flex w-full items-center gap-1.5 px-2.5 pt-1 pb-0.5 text-left text-[10.5px] text-faint hover:text-muted"
        >
          <span className={clsx("h-1.5 w-1.5 rounded-full", host.connected ? "bg-emerald-400/70" : "bg-red-400")} />
          {host.name}
          {!host.connected && (host.status === "needs_update" ? " · needs update" : " · offline")}
        </button>
      )}
      {entries.map((entry) =>
        entry.kind === "project" ? (
          <div key={entry.key} className="flex">
            <ProjectRow p={entry.project} {...row} />
          </div>
        ) : (
          <ProjectGroup
            key={entry.key}
            entry={entry}
            route={route}
            list={list}
            all={all}
            collapsed={collapsed}
            setCollapsedGroup={setCollapsedGroup}
            groupMenu={groupMenu}
            row={row}
          />
        ),
      )}
      {hiddenTotal && (
        <>
          <NavItem
            className="min-w-0"
            active={!hiddenOpen && off.some((p) => p.id === activeProject)}
            onClick={() =>
              setShowHidden((old) => {
                const next = new Set(old)
                if (hiddenOpen) next.delete(host.id)
                else next.add(host.id)
                return next
              })
            }
            expanded={hiddenOpen}
            title={hiddenOpen ? "Leave hidden projects out" : "Show hidden projects"}
            icon={<EyeOff size={14} className="text-faint" />}
            right={
              <span className="flex items-center gap-1.5">
                {!hiddenOpen && hiddenTotal.running ? <RunningDot /> : null}
                {!hiddenOpen && <Counts attention={hiddenTotal.attention} ready={hiddenTotal.ready} />}
                <ChevronRight size={13} className={clsx("text-faint transition-transform", hiddenOpen && "rotate-90")} />
              </span>
            }
          >
            {off.length} hidden
          </NavItem>
          {hiddenOpen && (
            <div role="group" aria-label={`Hidden projects${grouped ? ` on ${host.name}` : ""}`} className="ml-3 space-y-0.5 border-l border-line pl-1">
              {off.map((p) => (
                <div key={p.id} className="flex">
                  <ProjectRow p={p} dim {...row} />
                </div>
              ))}
            </div>
          )}
        </>
      )}
      {orphans.map((name) => {
        const s = stats[`g:${groupKey(host.id, name)}`]
        return (
          <NavItem
            key={name}
            className="min-w-0"
            active={route.name === "group" && route.hostId === host.id && route.group === name}
            onClick={() => navigate({ name: "group", hostId: host.id, group: name })}
            title={
              groupProjects(all, host.id, name).length
                ? `${name}'s projects are in other profiles; ${active}'s group tasks in it are here`
                : `${name} has no projects any more; its group tasks are still here`
            }
            icon={<Folder size={14} className="text-faint" />}
            right={
              <span className="flex items-center gap-1.5">
                {s?.running ? <RunningDot /> : null}
                <Counts attention={s?.attention ?? 0} ready={s?.ready ?? 0} />
              </span>
            }
          >
            <span className="italic">{name}</span>
          </NavItem>
        )
      })}
    </div>
  )
}
