import { Schema } from "effect"
import { Rpc, RpcGroup } from "effect/rpc"
import { Conflict, Invalid, NotFound, Unavailable } from "../errors.ts"
import { ProfileId, ProjectId, SubjectId } from "../ids.ts"
import { LearningSubject, LearningSubjectDetail, NewSubject, SubjectPatch } from "../learning.ts"
import { Auth, RequiredScope } from "../session.ts"

/**
 * HE-127: learning subjects (docs/plan/16-learning.md). Every call is `Unavailable` (`what: "learning"`) while the
 * `learning` experiment is off. Each change emits `learning`. A question's `expected` and `check` are null until it's
 * marked.
 */
export class LearningRpcs extends RpcGroup.make(
  /** A project's subjects, or a profile's (every project's, and those of no project): exactly one of the two. Oldest first. */
  Rpc.make("learning.subjects", {
    payload: { project_id: Schema.optional(ProjectId), profile_id: Schema.optional(ProfileId) },
    success: Schema.Array(LearningSubject),
    error: Schema.Union([NotFound, Invalid, Unavailable]),
  }).annotate(RequiredScope, "read"),
  /** A subject with its objectives and questions. */
  Rpc.make("learning.subject", { payload: { id: SubjectId }, success: LearningSubjectDetail, error: Schema.Union([NotFound, Unavailable]) }).annotate(
    RequiredScope,
    "read",
  ),
  /**
   * Makes a subject and its thread (a `task` event), and starts the thread. Of a project, or of a profile alone
   * (HE-135). `Conflict` (`duplicate_name`) for a name the project (or the profile, of its subjects of no project) has.
   */
  Rpc.make("learning.create", {
    payload: { subject: NewSubject },
    success: LearningSubject,
    error: Schema.Union([NotFound, Invalid, Conflict, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Renames (its thread too), rescopes, sets its guide, commit or status. `Invalid` for `known` while the rule says it isn't. */
  Rpc.make("learning.update", {
    payload: { id: SubjectId, patch: SubjectPatch },
    success: LearningSubject,
    error: Schema.Union([NotFound, Invalid, Conflict, Unavailable]),
  }).annotate(RequiredScope, "operate"),
  /** Deletes a subject, its objectives and questions, and its thread (its agent stopped). The other subjects are left. */
  Rpc.make("learning.remove", { payload: { id: SubjectId }, error: Schema.Union([NotFound, Unavailable]) }).annotate(RequiredScope, "operate"),
).middleware(Auth) {}
