// The board's routes: parse a path into a `Route` and back (inventory 10, section 7). Pure: `state/route.ts` keeps the
// page's URL as an atom over the History API and uses these.

export type Route =
  | { name: "home" }
  | { name: "profile"; profile: string }
  /** The profile's assistant, full width. */
  | { name: "assistant"; profile: string }
  | { name: "board"; projectId: string }
  /**
   * HE-130: a project's Learn page, its subjects (the `learning` experiment's), or one subject's page. HE-137: `guide` is
   * the page of the subject's guide being read ("" for its first), and missing on the subject's thread.
   */
  | { name: "learn"; projectId: string; subject?: string; guide?: string }
  /**
   * HE-130: a profile's Learn page, every one of its projects' subjects and (HE-135) its subjects of no project, or the
   * page of one of those (HE-137: with `guide`, as a project's subject's).
   */
  | { name: "profileLearn"; profile: string; subject?: string; guide?: string }
  /** HE-148: a project's generated images. */
  | { name: "images"; projectId: string }
  /** HE-163: a project's own assistant, full width as the profile's is. */
  | { name: "projectAssistant"; projectId: string }
  | { name: "group"; hostId: string; group: string }
  /** `tab` is the section of the settings open, the first one when it's missing. */
  | { name: "projectSettings"; projectId: string; tab?: string }
  | { name: "task"; taskId: string }
  /** `tab` is the section of the settings open, the first one when it's missing. */
  | { name: "settings"; tab?: string }
  /** Analytics, of profile `profile` (a name, profiles being merged across hosts by name) or, when it's missing, of every profile. */
  | { name: "analytics"; profile?: string }
  /** A page of the guide (docs/guide/<page>.md), its first one when `page` is missing. */
  | { name: "guide"; page?: string }
  | { name: "host"; hostId: string }
  /**
   * HE-34: a plugin's page, `/<plugin id>/<path>` (docs/plan/15-plugins.md): any first segment that isn't one of the
   * board's own and could be a plugin's id. The documents are one (HE-42): `/docs/<profile id>/d/<slug>/…`.
   */
  | { name: "plugin"; plugin: string; path: string }

/** A path segment, decoded; one with a malformed escape (a truncated or mangled link) is taken as it is. */
function decode(segment: string): string {
  try {
    return decodeURIComponent(segment)
  } catch {
    return segment
  }
}

/** What a plugin's id is (`@huntaway/plugin`'s rule; the board's own first segments are matched before it). */
const PLUGIN_ID = /^[a-z][a-z0-9_]{0,31}$/

/**
 * HE-137: the page of a subject's guide a path is at: `…/learn/<subject>/guide/<page…>` (a page's path may have folders
 * in it; "" is the guide's first page). Nothing when the path isn't on a subject's guide.
 */
const guideOf = (parts: ReadonlyArray<string>, subject: string | undefined): { guide?: string } =>
  subject && parts[4] === "guide" ? { guide: parts.slice(5).map(decode).join("/") } : {}

/** The end of a subject's page's path when it's on its guide. */
const guideHref = (r: { subject?: string; guide?: string }): string =>
  r.subject && r.guide !== undefined ? `/guide${r.guide === "" ? "" : `/${r.guide.split("/").map(encodeURIComponent).join("/")}`}` : ""

export function parse(path: string): Route {
  const parts = path.split("/").filter(Boolean)
  const [first, second, third, fourth] = parts
  switch (first) {
    case "profile":
      if (second && third === "learn") {
        return { name: "profileLearn", profile: decode(second), ...(fourth && { subject: decode(fourth) }), ...guideOf(parts, fourth) }
      }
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
      // `/t/<id>/board` was a subproject's board; subprojects are ordinary tasks now (docs/plan/README.md).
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
      return `/profile/${encodeURIComponent(r.profile)}`
    case "profileLearn":
      return `/profile/${encodeURIComponent(r.profile)}/learn${r.subject ? `/${encodeURIComponent(r.subject)}` : ""}${guideHref(r)}`
    case "learn":
      return `/p/${r.projectId}/learn${r.subject ? `/${encodeURIComponent(r.subject)}` : ""}${guideHref(r)}`
    case "images":
      return `/p/${r.projectId}/images`
    case "projectAssistant":
      return `/p/${r.projectId}/assistant`
    case "assistant":
      return `/assistant/${encodeURIComponent(r.profile)}`
    case "settings":
      return r.tab ? `/settings/${encodeURIComponent(r.tab)}` : "/settings"
    case "analytics":
      return r.profile ? `/analytics/${encodeURIComponent(r.profile)}` : "/analytics"
    case "guide":
      return r.page ? `/guide/${encodeURIComponent(r.page)}` : "/guide"
    case "host":
      return `/hosts/${r.hostId}`
    case "plugin":
      return `/${r.plugin}/${r.path.split("/").filter(Boolean).map(encodeURIComponent).join("/")}`
    case "task":
      return `/t/${r.taskId}`
    case "board":
      return `/p/${r.projectId}`
    case "group":
      return `/g/${encodeURIComponent(r.hostId)}/${encodeURIComponent(r.group)}`
    case "projectSettings":
    default:
      return `/p/${r.projectId}/settings${r.tab ? `/${encodeURIComponent(r.tab)}` : ""}`
  }
}

/**
 * A task open in a dialog over the page (`?task=<id>`, HE-30), or collapsed into a side panel beside it (`&side`), and
 * the tasks made from the same prompt as it compared over the page (`&compare`). An old link's `&expanded` is the
 * dialog, as it was.
 */
export interface Panel {
  readonly taskId: string
  readonly expanded: boolean
  readonly compare?: boolean
}

/** Pages a task can open beside. Elsewhere a task opens on its project's board. */
export const hasPanel = (r: Route): boolean => r.name === "board" || r.name === "group" || r.name === "profile"

export function panelUrl(path: string, panel: Panel | null): string {
  if (!panel) return path
  return `${path}?task=${encodeURIComponent(panel.taskId)}${panel.expanded ? "" : "&side"}${panel.compare === true ? "&compare" : ""}`
}

export function parsePanel(search: string): Panel | null {
  const q = new URLSearchParams(search)
  const taskId = q.get("task")
  return taskId ? { taskId, expanded: !q.has("side"), compare: q.has("compare") } : null
}

/** The task open in a dialog over the page (`modal=<id>`), beside the side panel's task if there is one. */
export const parseModal = (search: string): string | null => new URLSearchParams(search).get("modal")

/** Whether the compare view is open over a task's own page (`/t/<id>?compare`, HE-160). */
export const parseCompare = (search: string): boolean => new URLSearchParams(search).has("compare")

/** `/t/<id>?compare`: the compare view open over a task's page in thread-first mode. */
export const taskCompareUrl = (taskId: string): string => `${href({ name: "task", taskId })}?compare`

/** The board's own query parameters (the side panel's, the task dialog's), which a plugin's page isn't given. */
const BOARD_PARAMS = ["task", "side", "compare", "modal"]

/** A plugin page's query string (`?details=1`), without the board's own parameters: '' when it has none. */
export function pluginQuery(search: string): string {
  const q = new URLSearchParams(search)
  for (const name of BOARD_PARAMS) q.delete(name)
  return q.toString()
}

/** `pathAndSearch` without its task dialog (see parseModal). */
export const withoutModal = (pathAndSearch: string): string => pathAndSearch.replace(/([?&])modal=[^&]*&?/, "$1").replace(/[?&]$/, "")

/** `/p/<project>?task=<id>`: a task open on its project's board. */
export const boardTaskUrl = (projectId: string, taskId: string): string => panelUrl(href({ name: "board", projectId }), { taskId, expanded: true })

/** `/profile/<name>?task=<id>`: a task open on its profile's board. */
export const profileTaskUrl = (profile: string, taskId: string): string => panelUrl(href({ name: "profile", profile }), { taskId, expanded: true })

/** `/g/<host>/<group>?task=<id>`: a task open on a group's board. */
export const groupTaskUrl = (hostId: string, group: string, taskId: string): string =>
  panelUrl(href({ name: "group", hostId, group }), { taskId, expanded: true })

/** The plugin a path (`/docs/…?x`) is a page of, or null. */
const pluginOf = (pathAndSearch: string): string | null => {
  const r = parse(pathAndSearch.split(/[?#]/)[0] ?? "")
  return r.name === "plugin" ? r.plugin : null
}

/**
 * HE-86: where a plugin's pages were opened from (a task, a board…), kept in their history entries, for their header's
 * back link: the page `was` when going from it to `to`, the same as before while moving between the plugin's own pages
 * (`wasFrom`, the entry's), and null off its pages. A `replace` in place of another page (a redirect) keeps what it had.
 */
export function cameFrom(to: string, was: string, wasFrom: string | null, replace: boolean): string | null {
  const plugin = pluginOf(to)
  if (plugin === null) return null
  return pluginOf(was) === plugin || replace ? wasFrom : was
}

/** The `from` (see cameFrom) a history entry's state keeps, or null. */
export const stateFrom = (state: unknown): string | null => {
  const from: unknown = typeof state === "object" && state !== null ? Reflect.get(state, "from") : null
  return typeof from === "string" ? from : null
}
