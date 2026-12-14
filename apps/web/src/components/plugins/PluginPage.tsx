import { pluginHost, type Board } from "@huntaway/client"
import { ChevronLeft } from "lucide-react"
import { useEffect, useState } from "react"
import { parse, parseModal, parsePanel, type Route } from "../../router"
import { useBoard } from "../../state/board"
import { navigate, useCameFrom, usePluginQuery } from "../../state/route"
import { WindowControlsSpace } from "../layout/WindowControls"
import { MenuButton } from "../ui"
import { PluginFrame } from "./PluginFrame"
import { usePluginList } from "./usePlugins"

const STATIC_LABELS: Partial<Record<Route["name"], string>> = { settings: "Settings", analytics: "Analytics", guide: "Guide", home: "Home" }

function backLabel(b: Board, to: string): string | null {
  const [path = "", search = ""] = to.split("?")
  const q = `?${search}`
  const taskId = parseModal(q) ?? parsePanel(q)?.taskId
  if (taskId !== undefined) return b.tasks[taskId]?.key ?? null
  const r = parse(path)
  if (r.name === "task") return b.tasks[r.taskId]?.key ?? null
  if (r.name === "board" || r.name === "projectSettings" || r.name === "learn" || r.name === "images" || r.name === "projectAssistant")
    return b.projects.find((p) => p.id === r.projectId)?.name ?? null
  if (r.name === "group") return r.group
  if (r.name === "profile" || r.name === "assistant" || r.name === "profileLearn") return r.profile
  if (r.name === "host") return b.hosts.find((h) => h.id === r.hostId)?.name ?? null
  return STATIC_LABELS[r.name] ?? null
}

function BackLink({ to }: { to: string }) {
  const label = useBoard((b) => backLabel(b, to))
  return (
    <a
      href={to}
      onClick={(e) => {
        if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return
        e.preventDefault()
        navigate(to)
      }}
      className="no-drag flex shrink-0 items-center gap-0.5 text-[13px] text-muted hover:text-fg"
      title={`Back to ${label ?? "where you were"}`}
    >
      <ChevronLeft size={14} />
      <span className="max-w-48 truncate">{label === null ? "Back" : `Back to ${label}`}</span>
    </a>
  )
}

export function PluginPage({ route }: { route: Extract<Route, { name: "plugin" }> }) {
  const host = useBoard((s) => pluginHost(s, route.path))
  const plugins = usePluginList(host)
  const search = usePluginQuery()
  const from = useCameFrom()
  const plugin = plugins?.find((p) => p.id === route.plugin)
  const unknown = plugins !== null && plugin === undefined
  const [title, setTitle] = useState<string | null>(null)
  useEffect(() => {
    if (unknown) navigate("/", { replace: true })
  }, [unknown])
  if (plugin === undefined) return null
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="drag flex h-12 shrink-0 items-center gap-3 border-b border-line px-5 narrow:px-3">
        <MenuButton />
        {from !== null && <BackLink to={from} />}
        <h1 className="truncate text-[14px] font-semibold">{title ?? plugin.name}</h1>
        <WindowControlsSpace side="right" className="-mr-5" />
      </header>
      <div className="min-h-0 flex-1">
        {host && plugin.error === null && (
          <PluginFrame
            key={`${host}/${route.path}?${search}`}
            host={host}
            plugin={route.plugin}
            slot="page"
            path={route.path}
            search={search}
            fill
            onTitle={setTitle}
          />
        )}
        {plugin.error !== null && <p className="p-5 text-[13px] text-red-400">{`${plugin.name} isn't running: ${plugin.error}`}</p>}
      </div>
    </div>
  )
}
