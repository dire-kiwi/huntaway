// HE-130: what the Learn pages share (docs/plan/16-learning.md): a subject's guide as a page of the board, a guide
// given as a link or a slug, and how levels and statuses are said. Pure.
import type { Level, LevelCounts, ObjectiveNeeds, SubjectStatus } from "@huntaway/contracts"
import type { Route } from "../../router"
import { KIND_LABEL } from "../task/thread/QuizCard"

/** A Docs document a subject refers to (the docs plugin's): its page on the board. */
export const guideRoute = (profileId: string, slug: string): Route => ({ name: "plugin", plugin: "docs", path: `${profileId}/d/${slug}` })

/**
 * A subject's page: its project's, or (HE-135) its profile's for a subject of no project. HE-137: with `guide`, on its
 * Guide tab at that page of the guide ("" for its first).
 */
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

/** A Docs document's slug: as given, or out of a link to one of its pages (`…/docs/<profile>/d/<slug>/…`). */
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

/** How a subject's status is said, and its colour. */
export const STATUS_SAID: Readonly<Record<SubjectStatus, { readonly text: string; readonly className: string }>> = {
  learning: { text: "Learning", className: "bg-st-progress/15 text-sky-300" },
  paused: { text: "Paused", className: "bg-white/[0.06] text-muted" },
  known: { text: "Known", className: "bg-emerald-500/15 text-emerald-300" },
}

/** How a level is said, and its colours (a pill's, and a bar's segment). */
export const LEVEL_SAID: Readonly<Record<Level, { readonly text: string; readonly pill: string; readonly bar: string }>> = {
  solid: { text: "solid", pill: "bg-emerald-500/15 text-emerald-300", bar: "bg-emerald-400" },
  shaky: { text: "shaky", pill: "bg-amber-500/15 text-amber-300", bar: "bg-amber-400" },
  new: { text: "new", pill: "bg-white/[0.06] text-muted", bar: "bg-white/15" },
}

/** "3 solid · 1 shaky · 2 new", leaving out the levels none are at; "No objectives yet" for none at all. */
export function levelsText(levels: LevelCounts): string {
  const parts = (["solid", "shaky", "new"] as const).filter((l) => levels[l] > 0).map((l) => `${levels[l]} ${l}`)
  return parts.length ? parts.join(" · ") : "No objectives yet"
}

/** What the rule still wants of an objective, in a sentence: "2 more right answers, not Pick, one applied". */
export function needsText(needs: ObjectiveNeeds): string {
  const bits = [`${needs.answers} more right answer${needs.answers === 1 ? "" : "s"} without a hint`]
  if (needs.other_than.length) bits.push(`of a kind other than ${needs.other_than.map((k) => KIND_LABEL[k]).join(" or ")}`)
  if (needs.applied) bits.push("one of them applied (Predict, Fix or Write)")
  return bits.join(", ")
}
