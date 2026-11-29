import { useAtomValue } from "@effect/atom-react"
import { experimentsAtom } from "@huntaway/client"
import { Blocks, GraduationCap } from "lucide-react"
import type { Route } from "../../../router"
import { useBoard } from "../../../state/board"
import { navigate } from "../../../state/route"
import { usePlugins } from "../../plugins/usePlugins"
import { NavItem } from "./NavItem"

/** HE-130: the profile's Learn page, its projects' subjects and (HE-135) its subjects of no project, while the `learning` experiment is on. */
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

/** HE-34: the plugins' pages (docs/plan/15-plugins.md), the page's own host's: the docs plugin's documents among them. */
export function PluginEntries({ route }: { route: Route }) {
  const host = useBoard((s) => s.localHostId)
  const pages = usePlugins(host).filter((p) => p.nav !== null && p.error === null)
  if (pages.length === 0) return null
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
