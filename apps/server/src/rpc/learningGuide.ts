import { Effect } from "effect"
import { GuideRpcs, NotFound } from "@huntaway/contracts"
import { Guide } from "../learning/Guide.ts"
import { LEARNING_OFF } from "../learning/Learning.ts"

// HE-137: a subject's guide (docs/plan/16-learning.md, "The guide"). The service refuses while the experiment is off.

const subjectNotFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "subject", id: e.id }))
const commentNotFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "question", id: e.id }))

export const GuideHandlers = GuideRpcs.toLayer(
  Effect.gen(function* () {
    const guide = yield* Guide
    return GuideRpcs.of({
      "learning.guide": ({ id }) => guide.get(id).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.ask": ({ id, question }) => guide.ask(id, question).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.reply": ({ id, text }) => guide.reply(id, text).pipe(Effect.catchTag("CommentNotFound", commentNotFound)),
      "learning.resolve": ({ id, resolved }) => guide.resolve(id, resolved).pipe(Effect.catchTag("CommentNotFound", commentNotFound)),
      "learning.removeComment": ({ id }) => guide.removeComment(id).pipe(Effect.catchTag("CommentNotFound", commentNotFound)),
      "learning.file": ({ id, file }) => guide.file(id, file).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.saveFile": ({ id, file, content }) => guide.saveFile(id, file, content).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.resetFile": ({ id, file }) => guide.resetFile(id, file).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.languageServer": ({ id, language }) => guide.languageServer(id, language).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
    })
  }),
)

/**
 * A read-only server's (docs/plan/06-server.md, A read-only server): learning is off on a rehearsal, so the guide's
 * reads are unavailable there, as the subjects' are. Its changes are refused before they reach a handler.
 */
export const ReadOnlyGuideHandlers = GuideRpcs.toLayer(
  GuideRpcs.of({
    "learning.guide": () => Effect.fail(LEARNING_OFF),
    "learning.ask": () => Effect.fail(LEARNING_OFF),
    "learning.reply": () => Effect.fail(LEARNING_OFF),
    "learning.resolve": () => Effect.fail(LEARNING_OFF),
    "learning.removeComment": () => Effect.fail(LEARNING_OFF),
    "learning.file": () => Effect.fail(LEARNING_OFF),
    "learning.saveFile": () => Effect.fail(LEARNING_OFF),
    "learning.resetFile": () => Effect.fail(LEARNING_OFF),
    "learning.languageServer": () => Effect.fail(LEARNING_OFF),
  }),
)
