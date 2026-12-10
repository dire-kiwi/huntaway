import { useAtomValue } from "@effect/atom-react"
import { clsx } from "clsx"
import { Bot, GraduationCap, Pin } from "lucide-react"
import type { MouseEvent } from "react"
import { assistantProjectOf, experimentsAtom, hostHas, hostHasExperiment, type HostProject as Project } from "@huntaway/client"
import { Capability, type Host } from "@huntaway/contracts"
import { useBoard } from "../../../state/board"
import { navigate } from "../../../state/route"
import { ProfileAvatar } from "../../board/Board"
import { RunningDot } from "../../ui"
import { Counts, NavItem, type Stats } from "./NavItem"
import type { ProfileOf } from "./useProfileOf"

/** What every project's row is drawn from, besides its project. */
export type RowProps = {
  /** By project id, and by `g:<groupKey>` for a group's own tasks. */
  stats: Record<string, Stats>
  hosts: ReadonlyArray<Host>
  /** Whether projects are listed by host. */
  grouped: boolean
  /** The profile whose projects the sidebar lists. */
  active: string | undefined
  activeProject: string | null | undefined
  /** HE-130: the project whose Learn page (or a subject's) is open. */
  learnProject?: string | null | undefined
  /** HE-163: the project whose own assistant is open. */
  assistantProject?: string | null | undefined
  profileOf: ProfileOf
  isPinned: (p: Project) => boolean
  isFavorite: (p: Project) => boolean
  projectMenu: (e: MouseEvent, p: Project) => void
}

/** A project in the sidebar. `dim`: one that's hidden, listed under its host's hidden row. */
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
  // HE-133: and its own host has Learning (one with it off, or on a build older than it, hasn't the Learn page's calls).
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
  // HE-163: its own assistant, on a host that has project assistants.
  const assistantOpen = assistantProject === p.id
  const assists = hostHas(
    hosts.find((h) => h.id === p.host_id),
    Capability.projectAssistants,
  )
  // What it's doing, if it's been opened: "attention" when it needs the user, "running" while it works.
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
      {/* HE-163: its own assistant: shown on hover, while it's open or working or needs the user, and always on a phone. */}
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
      {/* HE-130: its Learn page, while the `learning` experiment is on: shown on hover, while it's open, and always on a phone. */}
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
