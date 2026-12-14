import type { Level, LevelCounts, ObjectiveNeeds, SubjectStatus } from "@huntaway/contracts"
import type { Route } from "../../router"
import { KIND_LABEL } from "../task/thread/QuizCard"

export const guideRoute = (profileId: string, slug: string): Route => ({ name: "plugin", plugin: "docs", path: `${profileId}/d/${slug}` })

export const subjectRoute = (
  at: { readonly projectId?: string | undefined; readonly profile?: string | undefined },
  subject: string,
  guide?: string,
): Route => {
  const on = guide === undefined ? {} : { guide }
  return at.projectId !== undefined
    ? { name: "learn", projectId: at.projectId, subject, ...on }
    : { name: "profileLearn", profile: at.profile ?? "", subject, ...on }
}

export function guideSlug(text: string): string {
  const given = text.trim()
  const link = /\/docs\/[^/]+\/d\/([^/?#]+)/.exec(given)
  if (!link?.[1]) return given
  try {
    return decodeURIComponent(link[1])
  } catch {
    return link[1]
  }
}

export const STATUS_SAID: Readonly<Record<SubjectStatus, { readonly text: string; readonly className: string }>> = {
  learning: { text: "Learning", className: "bg-st-progress/15 text-sky-300" },
  paused: { text: "Paused", className: "bg-white/[0.06] text-muted" },
  known: { text: "Known", className: "bg-emerald-500/15 text-emerald-300" },
}

export const LEVEL_SAID: Readonly<Record<Level, { readonly text: string; readonly pill: string; readonly bar: string }>> = {
  solid: { text: "solid", pill: "bg-emerald-500/15 text-emerald-300", bar: "bg-emerald-400" },
  shaky: { text: "shaky", pill: "bg-amber-500/15 text-amber-300", bar: "bg-amber-400" },
  new: { text: "new", pill: "bg-white/[0.06] text-muted", bar: "bg-white/15" },
}

export function levelsText(levels: LevelCounts): string {
  const parts = (["solid", "shaky", "new"] as const).filter((l) => levels[l] > 0).map((l) => `${levels[l]} ${l}`)
  return parts.length ? parts.join(" · ") : "No objectives yet"
}

export function needsText(needs: ObjectiveNeeds): string {
  return [
    `${needs.answers} more right answer${needs.answers === 1 ? "" : "s"} without a hint`,
    needs.other_than.length > 0 && `of a kind other than ${needs.other_than.map((k) => KIND_LABEL[k]).join(" or ")}`,
    needs.applied && "one of them applied (Predict, Fix or Write)",
  ]
    .filter(Boolean)
    .join(", ")
}
