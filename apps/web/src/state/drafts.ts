import type { ComposerDraft } from "@huntaway/client"
import { Effect, Schema } from "effect"
import { Atom } from "effect/reactivity"
import { stored, storedWithUnsaved } from "./storage"

const AttachmentRef = Schema.Struct({ id: Schema.String, name: Schema.String, path: Schema.String })
const ComposerDraftSchema = Schema.NullOr(
  Schema.Struct({ text: Schema.String, files: Schema.Array(AttachmentRef).pipe(Schema.withDecodingDefaultKey(Effect.succeed([]))) }),
)

export const composerDraftKey = (task: { readonly host_id: string; readonly id: string }): string => `ia.composer.draft.${task.host_id}:${task.id}`

export const [composerDraftAtom, composerUnsavedAtom] = storedWithUnsaved<ComposerDraft | null, typeof ComposerDraftSchema.Encoded>(
  ComposerDraftSchema,
  null,
  (v) => v === null || (v.text.trim() === "" && v.files.length === 0),
)

const Side = Schema.Literals(["old", "new"])
const CommentLines = {
  where: Schema.String,
  source: Schema.String,
  path: Schema.String,
  side: Side,
  start: Schema.Finite,
  end: Schema.Finite,
  at: Schema.Struct({ side: Side, line: Schema.Finite }),
  lines: Schema.Array(Schema.String),
}

export const LineComment = Schema.Struct({ ...CommentLines, id: Schema.String, note: Schema.String })
export type LineComment = typeof LineComment.Type
export const CommentDraft = Schema.Struct({ ...CommentLines, id: Schema.String, of: Schema.optional(Schema.String), note: Schema.String })
export type CommentDraft = typeof CommentDraft.Type

export const LineReview = Schema.Struct({ comments: Schema.Array(LineComment), drafts: Schema.Array(CommentDraft) })
export type LineReview = typeof LineReview.Type

const EMPTY_REVIEW: LineReview = { comments: [], drafts: [] }
export const lineReviewKey = (hostId: string, taskId: string): string => `ia.review.${hostId}:${taskId}`
export const [lineReviewAtom, lineReviewUnsavedAtom] = storedWithUnsaved(LineReview, EMPTY_REVIEW, (v) => v.comments.length === 0 && v.drafts.length === 0)
export const quizDraftAtom = Atom.family((question: string) => stored(`ia.quiz.draft.${question}`, Schema.NullOr(Schema.String), null))
export const PlanValue = Schema.Struct({ v: Schema.Array(Schema.String), o: Schema.optional(Schema.String) })
export type PlanValue = typeof PlanValue.Type
export type PlanAnswers = Record<string, PlanValue>
