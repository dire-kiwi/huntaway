import { Context, Effect, Layer } from "effect"
import type { TaskId } from "@huntaway/contracts"
import { Runs } from "../runs/Runs.ts"
import { reachesAgent } from "../runs/queue.ts"
import { Permissions } from "./Permissions.ts"
import { Questions } from "./Questions.ts"

export class UserMessages extends Context.Service<UserMessages>()("huntaway-server/permissions/UserMessages", {
  make: Effect.gen(function* () {
    const runs = yield* Runs
    const questions = yield* Questions
    const permissions = yield* Permissions

    const send = Effect.fn("UserMessages.send")(function* (task: TaskId, text: string, queue?: boolean) {
      const sent = yield* runs.send(task, { text, source: "user", ...(queue === true ? { queue } : {}) })
      if (reachesAgent(text)) {
        yield* questions.settle(task, "replied")
        if (queue !== true) yield* permissions.skipFor(task)
      }
      return sent
    })

    return { send }
  }),
}) {
  static readonly layer = Layer.effect(UserMessages, UserMessages.make)
}
