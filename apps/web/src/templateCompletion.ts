export interface TemplateGraph {
  readonly nodes: ReadonlyArray<{
    readonly id: string
    readonly kind: string
    readonly name?: string | null | undefined
    readonly output?: string | null | undefined
  }>
}

export interface TemplateValue {
  readonly name: string
  readonly label: string
}

const VALUES: TemplateValue[] = [
  { name: "task.key", label: "The task's key" },
  { name: "task.title", label: "The task's title" },
  { name: "task.description", label: "The task's description" },
  { name: "branch", label: "The task's branch" },
  { name: "commit", label: "The commit the run is on" },
  { name: "workflow", label: "The workflow's name" },
  { name: "issues", label: "The issues the run's verdict steps found" },
]

export function templateValues(graph: TemplateGraph, self?: string): TemplateValue[] {
  const out = [...VALUES]
  for (const n of graph.nodes) {
    if (n.id === self) continue
    const name = n.name ?? n.id
    if (n.kind === "agent") {
      out.push({ name: `${n.id}.text`, label: n.output === "verdict" ? `${name}'s summary` : `${name}'s last message` })
      if (n.output === "verdict")
        out.push({ name: `${n.id}.issues`, label: `The issues ${name} found` }, { name: `${n.id}.verdict`, label: `${name}'s verdict: pass or issues` })
    } else if (n.kind === "open_pr") out.push({ name: `${n.id}.text`, label: "The pull request's address" })
    else if (n.kind === "split") out.push({ name: `${n.id}.path`, label: "The path the A/B test took: A, B…" })
  }
  return out
}

export function templateTyped(text: string, caret: number): { start: number; query: string } | null {
  const before = text.slice(0, caret)
  const start = before.lastIndexOf("{{")
  if (start < 0) return null
  const query = before.slice(start + 2)
  return /^\s*[\w.-]*$/.test(query) ? { start, query: query.trim() } : null
}

export function templateMatches(values: ReadonlyArray<TemplateValue>, query: string): TemplateValue[] {
  const q = query.toLowerCase()
  const starts = values.filter((v) => v.name.toLowerCase().startsWith(q))
  return [...starts, ...values.filter((v) => !starts.includes(v) && v.name.toLowerCase().includes(q))]
}

export function templatePick(text: string, caret: number, start: number, name: string): { text: string; caret: number } {
  const rest = /^[\w.-]*\s*\}\}/.exec(text.slice(caret))
  const put = `{{${name}}}`
  return { text: text.slice(0, start) + put + text.slice(caret + (rest ? rest[0].length : 0)), caret: start + put.length }
}
