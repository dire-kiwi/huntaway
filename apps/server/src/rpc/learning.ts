import { Effect } from "effect"
import { Invalid, LearningRpcs, NotFound } from "@huntaway/contracts"
import { Learning } from "../learning/Learning.ts"
import { actor } from "./tasks.ts"

// HE-127: learning subjects (docs/plan/16-learning.md). The service refuses while the experiment is off.

const subjectNotFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "subject", id: e.id }))
const projectNotFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "project", id: e.id }))
const profileNotFound = (e: { readonly id: string }) => Effect.fail(new NotFound({ what: "profile", id: e.id }))

export const LearningHandlers = LearningRpcs.toLayer(
  Effect.gen(function* () {
    const learning = yield* Learning
    return LearningRpcs.of({
      "learning.subjects": ({ project_id, profile_id }) =>
        project_id !== undefined && profile_id === undefined
          ? learning.subjects({ project: project_id }).pipe(Effect.catchTags({ ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound }))
          : profile_id !== undefined && project_id === undefined
            ? learning.subjects({ profile: profile_id }).pipe(Effect.catchTags({ ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound }))
            : Effect.fail(new Invalid({ field: "project_id", reason: "give a project or a profile, not both" })),
      "learning.subject": ({ id }) => learning.subject(id).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.create": ({ subject }) =>
        learning.create(subject).pipe(Effect.catchTags({ ProjectNotFound: projectNotFound, ProfileNotFound: profileNotFound })),
      "learning.update": ({ id, patch }) => learning.update(id, patch).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
      "learning.remove": ({ id }) => Effect.flatMap(actor, (by) => learning.remove(id, by)).pipe(Effect.catchTag("SubjectNotFound", subjectNotFound)),
    })
  }),
)
