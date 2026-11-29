import { Schema } from "effect"
import { Rpc, RpcGroup } from "effect/rpc"
import { Invalid, NotFound, Unavailable } from "../errors.ts"
import { GuideCommentId, SubjectId } from "../ids.ts"
import { GuideComment, GuideFile, GuideFileRef, LanguageServerTicket, LearningGuide, NewGuideQuestion } from "../learningGuide.ts"
import { Auth, RequiredScope } from "../session.ts"

/**
 * HE-137: a subject's guide on the board (docs/plan/16-learning.md, "The guide"): its pages, the questions asked on
 * them, the files its editors show, and their language servers. Every call is `Unavailable` (`what: "learning"`) while
 * the `learning` experiment is off. A change to the guide or its questions emits `learning`.
 */
export class GuideRpcs extends RpcGroup.make(
  /** A subject's guide: its pages in reading order, and the questions asked on it. No pages while none is published. */
  Rpc.make("learning.guide", { payload: { id: SubjectId }, success: LearningGuide, error: Schema.Union([NotFound, Unavailable]) }).annotate(
    RequiredScope,
    "read",
  ),
  /**
   * Asks about a passage of a guide's page: the question is kept under it, and the subject's agent is sent it to answer
   * there (`guide_answer`). `Unavailable` when the subject's thread is gone.
   */
  Rpc.make("learning.ask", {
    payload: { id: SubjectId, question: NewGuideQuestion },
    success: GuideComment,
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Says more under a question (it's asked again, opened again if it was resolved): the agent is sent it to answer. */
  Rpc.make("learning.reply", {
    payload: { id: GuideCommentId, text: Schema.String },
    success: GuideComment,
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Folds a question away as resolved, or opens it again. */
  Rpc.make("learning.resolve", {
    payload: { id: GuideCommentId, resolved: Schema.Boolean },
    success: GuideComment,
    error: Schema.Union([NotFound, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Deletes a question and what was said under it. */
  Rpc.make("learning.removeComment", { payload: { id: GuideCommentId }, error: Schema.Union([NotFound, Unavailable]) }).annotate(RequiredScope, "operate"),
  /**
   * A file for one of the guide's editors: the user's own copy if they edited it, else the file as it is in the
   * repository or the thread's folder. `Invalid` for a path outside its root, a file that isn't text or is too long.
   */
  Rpc.make("learning.file", {
    payload: { id: SubjectId, file: GuideFileRef },
    success: GuideFile,
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "read"),
  /** Keeps the user's copy of a file (in the thread's folder, under `edits/`: the repository is never written). */
  Rpc.make("learning.saveFile", {
    payload: { id: SubjectId, file: GuideFileRef, content: Schema.String },
    success: GuideFile,
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Drops the user's copy of a file: it's the file as it is again. */
  Rpc.make("learning.resetFile", {
    payload: { id: SubjectId, file: GuideFileRef },
    success: GuideFile,
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /**
   * A ticket for a language server's socket for `language` (`typescript`, `rust`…) in the subject's repository and
   * folder. `Unavailable` (`what: "language server"`) when the host has none for the language: its reason says what to
   * install.
   */
  Rpc.make("learning.languageServer", {
    payload: { id: SubjectId, language: Schema.String },
    success: LanguageServerTicket,
    error: Schema.Union([NotFound, Unavailable]),
  }).annotate(RequiredScope, "operate"),
).middleware(Auth) {}
