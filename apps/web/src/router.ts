export type Route =
  | { name: "home" }
  | { name: "profile"; profile: string }
  | { name: "assistant"; profile: string }
  | { name: "board"; projectId: string }
  | { name: "learn"; projectId: string; subject?: string; guide?: string }
  | { name: "profileLearn"; profile: string; subject?: string; guide?: string }
  | { name: "images"; projectId: string }
  | { name: "projectAssistant"; projectId: string }
  | { name: "group"; hostId: string; group: string }
  | { name: "projectSettings"; projectId: string; tab?: string }
  | { name: "task"; taskId: string }
  | { name: "settings"; tab?: string }
  | { name: "analytics"; profile?: string }
  | { name: "guide"; page?: string }
  | { name: "host"; hostId: string }
  | { name: "plugin"; plugin: string; path: string }

function decode(segment: string): string {
  try {
    return decodeURIComponent(segment)
  } catch {
    return segment
  }
}

const enc = encodeURIComponent
const PLUGIN_ID = /^[a-z][a-z0-9_]{0,31}$/

const guideOf = (parts: ReadonlyArray<string>, subject: string | undefined): { guide?: string } =>
  subject && parts[4] === "guide" ? { guide: parts.slice(5).map(decode).join("/") } : {}

const guideHref = (r: { subject?: string; guide?: string }): string =>
  r.subject && r.guide !== undefined ? `/guide${r.guide === "" ? "" : `/${r.guide.split("/").map(enc).join("/")}`}` : ""

export function parse(path: string): Route {
  const parts = path.split("/").filter(Boolean)
  const [first, second, third, fourth] = parts
  switch (first) {
    case "profile":
      if (second && third === "learn")
        return { name: "profileLearn", profile: decode(second), ...(fourth && { subject: decode(fourth) }), ...guideOf(parts, fourth) }
      if (second) return { name: "profile", profile: decode(second) }
      break
    case "assistant":
      if (second) return { name: "assistant", profile: decode(second) }
      break
    case "settings":
      return second ? { name: "settings", tab: decode(second) } : { name: "settings" }
    case "analytics":
      return second ? { name: "analytics", profile: decode(second) } : { name: "analytics" }
    case "guide":
      return second ? { name: "guide", page: decode(second) } : { name: "guide" }
    case "hosts":
      if (second) return { name: "host", hostId: second }
      break
    case "t":
      if (second) return { name: "task", taskId: second }
      break
    case "g":
      if (second && third) return { name: "group", hostId: decode(second), group: decode(third) }
      break
    case "p":
      if (!second) break
      if (third === "settings") return { name: "projectSettings", projectId: second, ...(fourth && { tab: decode(fourth) }) }
      if (third === "learn") return { name: "learn", projectId: second, ...(fourth && { subject: decode(fourth) }), ...guideOf(parts, fourth) }
      if (third === "images") return { name: "images", projectId: second }
      if (third === "assistant") return { name: "projectAssistant", projectId: second }
      return { name: "board", projectId: second }
    case undefined:
      break
    default:
      if (PLUGIN_ID.test(first)) return { name: "plugin", plugin: first, path: parts.slice(1).map(decode).join("/") }
      break
  }
  return { name: "home" }
}

export function href(r: Route): string {
  switch (r.name) {
    case "home":
      return "/"
    case "profile":
      return `/profile/${enc(r.profile)}`
    case "profileLearn":
      return `/profile/${enc(r.profile)}/learn${r.subject ? `/${enc(r.subject)}` : ""}${guideHref(r)}`
    case "learn":
      return `/p/${r.projectId}/learn${r.subject ? `/${enc(r.subject)}` : ""}${guideHref(r)}`
    case "images":
      return `/p/${r.projectId}/images`
    case "projectAssistant":
      return `/p/${r.projectId}/assistant`
    case "assistant":
      return `/assistant/${enc(r.profile)}`
    case "settings":
      return r.tab ? `/settings/${enc(r.tab)}` : "/settings"
    case "analytics":
      return r.profile ? `/analytics/${enc(r.profile)}` : "/analytics"
    case "guide":
      return r.page ? `/guide/${enc(r.page)}` : "/guide"
    case "host":
      return `/hosts/${r.hostId}`
    case "plugin":
      return `/${r.plugin}/${r.path.split("/").filter(Boolean).map(enc).join("/")}`
    case "task":
      return `/t/${r.taskId}`
    case "board":
      return `/p/${r.projectId}`
    case "group":
      return `/g/${enc(r.hostId)}/${enc(r.group)}`
    case "projectSettings":
      return `/p/${r.projectId}/settings${r.tab ? `/${enc(r.tab)}` : ""}`
    default:
      return "/"
  }
}

export interface Panel {
  readonly taskId: string
  readonly expanded: boolean
  readonly compare?: boolean
}

export const hasPanel = (r: Route): boolean => r.name === "board" || r.name === "group" || r.name === "profile"

export const panelUrl = (path: string, panel: Panel | null): string =>
  panel ? `${path}?task=${enc(panel.taskId)}${panel.expanded ? "" : "&side"}${panel.compare === true ? "&compare" : ""}` : path

export function parsePanel(search: string): Panel | null {
  const q = new URLSearchParams(search)
  const taskId = q.get("task")
  return taskId ? { taskId, expanded: !q.has("side"), compare: q.has("compare") } : null
}

export const parseModal = (search: string): string | null => new URLSearchParams(search).get("modal")
export const parseCompare = (search: string): boolean => new URLSearchParams(search).has("compare")
export const taskCompareUrl = (taskId: string): string => `${href({ name: "task", taskId })}?compare`

const BOARD_PARAMS = ["task", "side", "compare", "modal"]

export function pluginQuery(search: string): string {
  const q = new URLSearchParams(search)
  for (const name of BOARD_PARAMS) q.delete(name)
  return q.toString()
}

export const withoutModal = (pathAndSearch: string): string => pathAndSearch.replace(/([?&])modal=[^&]*&?/, "$1").replace(/[?&]$/, "")
export const boardTaskUrl = (projectId: string, taskId: string): string => panelUrl(href({ name: "board", projectId }), { taskId, expanded: true })
export const profileTaskUrl = (profile: string, taskId: string): string => panelUrl(href({ name: "profile", profile }), { taskId, expanded: true })
export const groupTaskUrl = (hostId: string, group: string, taskId: string): string =>
  panelUrl(href({ name: "group", hostId, group }), { taskId, expanded: true })

const pluginOf = (pathAndSearch: string): string | null => {
  const r = parse(pathAndSearch.split(/[?#]/)[0] ?? "")
  return r.name === "plugin" ? r.plugin : null
}

export function cameFrom(to: string, was: string, wasFrom: string | null, replace: boolean): string | null {
  const plugin = pluginOf(to)
  return plugin === null ? null : pluginOf(was) === plugin || replace ? wasFrom : was
}

export const stateFrom = (state: unknown): string | null => {
  const from: unknown = typeof state === "object" && state !== null ? Reflect.get(state, "from") : null
  return typeof from === "string" ? from : null
}
