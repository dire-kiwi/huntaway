import { Effect, Schema } from "effect"
import { Atom } from "effect/reactivity"
import type { ComposerDraft } from "@huntaway/client"
import { stored, storedWithUnsaved } from "./storage"

// User work that must not be lost: composer drafts, Changes tab line comments, quiz drafts, and plan answer types.

const AttachmentRef = Schema.Struct({ id: Schema.String, name: Schema.String, path: Schema.String })
const ComposerDraftSchema = Schema.NullOr(
  Schema.Struct({
    text: Schema.String,
    files: Schema.Array(AttachmentRef).pipe(Schema.withDecodingDefaultKey(Effect.succeed([]))),
  }),
)

/** The key a task's composer draft is kept under (`ia.composer.draft.<host>:<task>`). */
export const composerDraftKey = (task: { readonly host_id: string; readonly id: string }): string => `ia.composer.draft.${task.host_id}:${task.id}`

/** Unsent composer drafts and whether browser storage rejected keeping them; an empty draft is not stored. */
export const [composerDraftAtom, composerUnsavedAtom] = storedWithUnsaved<ComposerDraft | null, typeof ComposerDraftSchema.Encoded>(
  ComposerDraftSchema,
  null,
  (v) => v === null || (v.text.trim() === "" && v.files.length === 0),
)

const Side = Schema.Literals(["old", "new"])

/** The lines a comment on a diff is on (changes/lineComments.ts says what each field is). */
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

/** A task's comments on its diff for its agent, and the ones still being written. */
export const LineReview = Schema.Struct({ comments: Schema.Array(LineComment), drafts: Schema.Array(CommentDraft) })
export type LineReview = typeof LineReview.Type

const EMPTY_REVIEW: LineReview = { comments: [], drafts: [] }

/** The key a task's line comments are kept under (`ia.review.<host>:<task>`). */
export const lineReviewKey = (hostId: string, taskId: string): string => `ia.review.${hostId}:${taskId}`

/** A task's line comments and drafts, and whether browser storage rejected keeping them; an empty review is not stored. */
export const [lineReviewAtom, lineReviewUnsavedAtom] = storedWithUnsaved(LineReview, EMPTY_REVIEW, (v) => v.comments.length === 0 && v.drafts.length === 0)

/** HE-130: a quiz card's unsent answer (`ia.quiz.draft.<question id>`), null once answered or empty. */
export const quizDraftAtom = Atom.family((question: string) => stored(`ia.quiz.draft.${question}`, Schema.NullOr(Schema.String), null))

/** A plan question's value: what's chosen or typed, and an "Other" choice's text. */
export const PlanValue = Schema.Struct({ v: Schema.Array(Schema.String), o: Schema.optional(Schema.String) })
export type PlanValue = typeof PlanValue.Type

/** The answers to a plan's questions, by the question's name. */
export type PlanAnswers = Record<string, PlanValue>
