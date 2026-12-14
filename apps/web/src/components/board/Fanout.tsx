import { clsx } from "clsx"
import { Cpu } from "lucide-react"
import { agentOf, taskKey, type HostAgentConfig as ClaudeConfig, type HostTask as Task } from "@huntaway/client"
import { useBoard } from "../../state/board"
import { openCompare } from "../../state/route"
import { taskConfig, useShallow } from "../boardHelpers"
import { CARD_BADGE } from "../ui"

export const useFanout = (task: Task): Task[] =>
  useBoard(
    useShallow((s) =>
      task.fanout_id
        ? Object.values(s.tasks)
            .filter((t) => t.host_id === task.host_id && t.fanout_id === task.fanout_id)
            .toSorted((a, b) => a.created_at.localeCompare(b.created_at) || a.number - b.number)
        : [],
    ),
  )

export const useConfigsOf = (tasks: Task[]): (ClaudeConfig | undefined)[] => useBoard(useShallow((s) => tasks.map((t) => taskConfig(s, t))))

export function harnessLabels(tasks: Task[], configs: (ClaudeConfig | undefined)[]): string[] {
  const mixed = new Set(configs.map((c) => c?.id ?? "")).size > 1
  return tasks.map((t, i) => {
    const c = configs[i]
    const agent = c && agentOf(c)
    const model = t.model || (agent === "codex" ? "Codex's default" : agent === "acp" ? "the agent's default" : "default model")
    return mixed && c ? `${model} · ${c.name}` : model
  })
}

export function FanoutBadge({ task }: { task: Task }) {
  const tasks = useFanout(task)
  const configs = useConfigsOf(tasks)
  if (tasks.length < 2) return null
  const labels = harnessLabels(tasks, configs)
  const i = tasks.findIndex((t) => t.id === task.id)
  const others = tasks.filter((t) => t.id !== task.id).map((t) => `${taskKey(t)} (${labels[tasks.indexOf(t)]})`)
  return (
    <button
      className={clsx(CARD_BADGE, "min-w-0 text-muted hover:text-fg hover:underline")}
      title={`Made from the same prompt as ${others.join(", ")}\n\nClick to compare them.`}
      onClick={(e) => {
        e.stopPropagation()
        openCompare(task.id)
      }}
    >
      <Cpu size={11} className="shrink-0" /> <span className="truncate">{labels[i]}</span>
    </button>
  )
}
