import { Context, Effect, Layer, Ref } from "effect"
import { Invalid } from "@huntaway/contracts"
import type { ProjectId } from "@huntaway/contracts"

export interface RepoFacts {
  readonly repository: string
  readonly branches: ReadonlyArray<string>
}
export type BranchReader = (project: ProjectId) => Effect.Effect<RepoFacts, Invalid>

export class RepoBranches extends Context.Service<RepoBranches>()("huntaway-server/tasks/RepoBranches", {
  make: Effect.gen(function* () {
    const reader = yield* Ref.make<BranchReader | null>(null)
    return {
      register: (r: BranchReader) => Ref.set(reader, r),
      read: (project: ProjectId) =>
        Effect.flatMap(Ref.get(reader), (r) =>
          r === null ? Effect.fail(new Invalid({ field: "also_in", reason: "this server can't read the repositories' branches" })) : r(project),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
