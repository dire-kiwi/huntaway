import type { HostTask as Task } from "@huntaway/client"
import { modelName, type ModelFallback } from "@huntaway/contracts"
import { clsx } from "clsx"
import { ShieldAlert } from "lucide-react"
import { localeString } from "../ui/dates"

export const fallbackTitle = (f: ModelFallback): string => {
  const [from, to] = [modelName(f.from), modelName(f.to)]
  const why = f.reason === "refusal" ? `${from}'s safeguards flagged this session` : `${from} failed`
  return `${why} (${localeString(f.at)}), so ${to} answers it instead of ${from}.`
}

export function ModelFallbackBadge({ task, className }: { task: Task; className?: string | undefined }) {
  const f = task.model_fallback
  if (!f) return null
  return (
    <span className={clsx(className, "text-amber-300")} title={fallbackTitle(f)}>
      <ShieldAlert size={11} className="shrink-0" /> {modelName(f.to)}
    </span>
  )
}
