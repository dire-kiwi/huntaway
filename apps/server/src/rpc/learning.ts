import { Effect, Layer } from "effect"
import { GuideRpcs, Invalid, LearningRpcs } from "@huntaway/contracts"
import { Guide } from "../learning/Guide.ts"
import { Learning } from "../learning/Learning.ts"
import { actor, notFound, profileNotFound, projectNotFound } from "./errors.ts"

const subjectNotFound = notFound("subject")
const commentNotFound = notFound("question")

export const LearningHandlers = LearningRpcs.toLayer(
  Effect.gen(function* () {
    const learning = yield* Learning
    const owners = { ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound }
    return LearningRpcs.of({
      "learning.subjects": ({ project_id, profile_id }) =>
        project_id !== undefined && profile_id === undefined
          ? learning.subjects({ project: project_id }).pipe(Effect.catchTags(owners))
          : profile_id !== undefined && project_id === undefined
            ? learning.subjects({ profile: profile_id }).pipe(Effect.catchTags(owners))
            : Effect.fail(new Invalid({ field: "project_id", reason: "give a project or a profile, not both" })),
      "learning.subject": ({ id }) => learning.subject(id).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.create": ({ subject }) => learning.create(subject).pipe(Effect.catchTags(owners)),
      "learning.update": ({ id, patch }) => learning.update(id, patch).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.remove": ({ id }) => Effect.flatMap(actor, (by) => learning.remove(id, by)).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
    })
  }),
)

export const AllLearningHandlers = Layer.merge(
  LearningHandlers,
  GuideRpcs.toLayer(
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
  ),
)
