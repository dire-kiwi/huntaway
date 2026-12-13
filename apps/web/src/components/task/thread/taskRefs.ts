import { keyPrefix, type HostTask as Task } from "@huntaway/client"
import type { Nodes, PhrasingContent, Root, Text } from "mdast"
import type { State } from "../../boardHelpers"

export const TASK_REF = /(?<![\w./:#@-])(?:([\w.-]*\w):)?([A-Z][A-Z0-9]*-\d+)(?![\w-]|\.\w)/g
export const TASK_REF_TAG = "task-ref"

function splitText(node: Text): PhrasingContent[] | null {
  const out: PhrasingContent[] = []
  let last = 0
  for (const m of node.value.matchAll(TASK_REF)) {
    if (m.index > last) out.push({ type: "text", value: node.value.slice(last, m.index) })
    out.push({
      type: "text",
      value: m[0],
      data: { hName: TASK_REF_TAG, hProperties: { taskKey: m[2], profile: m[1] ?? "" }, hChildren: [{ type: "text", value: m[0] }] },
    })
    last = m.index + m[0].length
  }
  if (!out.length) return null
  if (last < node.value.length) out.push({ type: "text", value: node.value.slice(last) })
  return out
}

const SKIP = new Set(["link", "linkReference", "code", "inlineCode", "html"])

function visit(node: Nodes) {
  if (SKIP.has(node.type) || !("children" in node)) return
  const children: ReadonlyArray<Nodes> = node.children
  Reflect.set(
    node,
    "children",
    children.flatMap((c): Nodes[] => (c.type === "text" ? (splitText(c) ?? [c]) : (visit(c), [c]))),
  )
}

export const remarkTaskRefs = () => (tree: Root) => visit(tree)

type Index = Map<string, Task[]>
let cached: { tasks: Readonly<Record<string, Task>>; projects: unknown; index: Index } | null = null

function taskIndex(tasks: Readonly<Record<string, Task>>, projects: ReadonlyArray<{ id: string; key: string; former_keys?: ReadonlyArray<string> }>): Index {
  if (cached?.tasks === tasks && cached.projects === projects) return cached.index
  const byId = new Map(projects.map((p) => [p.id, p]))
  const index: Index = new Map()
  const add = (key: string, t: Task) => {
    const list = index.get(key)
    if (list) list.push(t)
    else index.set(key, [t])
  }
  for (const t of Object.values(tasks)) {
    if (t.kind === "review") continue
    const p = t.project_id ? byId.get(t.project_id) : undefined
    add(`${keyPrefix(t, p)}-${t.number}`, t)
    for (const k of p?.former_keys ?? []) add(`${k}-${t.number}`, t)
  }
  cached = { tasks, projects, index }
  return index
}

export function resolveTaskRef(
  s: Pick<State, "tasks" | "projects" | "profiles">,
  key: string,
  profile: string,
  near: Task | undefined,
  active: string | null,
): { task: Task; qualified: boolean } | null {
  const found = taskIndex(s.tasks, s.projects).get(key.toUpperCase())
  if (!found?.length) return null
  const profileOf = (t: Task) => s.profiles.find((p) => p.host_id === t.host_id && p.id === t.profile_id)?.name
  if (profile) {
    const inProfile = found.filter((t) => profileOf(t)?.toLowerCase() === profile.toLowerCase() || t.profile_id === profile)
    const first = inProfile.find((t) => t.host_id === near?.host_id) ?? inProfile[0]
    if (first) return { task: first, qualified: true }
  }
  const task =
    found.find((t) => t.host_id === near?.host_id && t.profile_id === near?.profile_id) ??
    (active === null ? undefined : found.find((t) => profileOf(t) === active)) ??
    found[0]
  return task ? { task, qualified: false } : null
}
