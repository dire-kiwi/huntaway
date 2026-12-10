import { Effect } from "effect"
import { AssistantRpcs, NotFound } from "@huntaway/contracts"
import { Assistant, ownerOf } from "../assistant/Assistant.ts"
import { Brief } from "../assistant/Brief.ts"
import { Google } from "../assistant/Google.ts"
import { Tracked } from "../assistant/Tracked.ts"
import { AssistantHost } from "../hosts/AssistantHost.ts"
import type { SendRefused } from "../runs/Runs.ts"
import type { TaskNotFound } from "../tasks/Tasks.ts"
import { sendRefused } from "./tasks.ts"

const taskNotFound = (e: TaskNotFound) => Effect.fail(new NotFound({ what: "task", id: e.id }))
const sent = { TaskNotFound: taskNotFound, SendRefused: (e: SendRefused) => sendRefused(e) }

export const AssistantHandlers = AssistantRpcs.toLayer(
  Effect.gen(function* () {
    const assistant = yield* Assistant
    const brief = yield* Brief
    const google = yield* Google
    const tracked = yield* Tracked
    const assistantHost = yield* AssistantHost
    return AssistantRpcs.of({
      // Where the profile's assistant runs: sent to its host when that's another (7.4), unless this host's own is asked for
      // (or it's a project's, HE-163, which is on the project's host).
      "assistant.get": ({ profile_id, project_id, here }) => assistantHost.get(ownerOf(profile_id, project_id), here ?? false),
      "assistant.send": ({ profile_id, project_id, text, here }) =>
        assistantHost.send(ownerOf(profile_id, project_id), text, here ?? false).pipe(Effect.catchTags(sent)),
      "assistant.memory": ({ profile_id, project_id }) => assistant.memory(ownerOf(profile_id, project_id)),
      "assistant.memoryFile": ({ profile_id, project_id, path, rev }) => assistant.memoryFile(ownerOf(profile_id, project_id), path, rev ?? null),
      "assistant.writeMemoryFile": ({ profile_id, project_id, path, content, expected, force }) =>
        assistant.writeMemoryFile(ownerOf(profile_id, project_id), path, content, expected ?? null, force ?? false),
      "assistant.memoryHistory": ({ profile_id, project_id, path }) => assistant.memoryHistory(ownerOf(profile_id, project_id), path ?? null),
      "assistant.memoryDiff": ({ profile_id, project_id, rev, path }) => assistant.memoryDiff(ownerOf(profile_id, project_id), rev, path ?? null),
      "assistant.restoreMemory": ({ profile_id, project_id, path, rev }) => assistant.restoreMemory(ownerOf(profile_id, project_id), path, rev),
      "assistant.importMemory": ({ profile_id, project_id, text }) =>
        assistant.importMemory(ownerOf(profile_id, project_id), text).pipe(Effect.catchTags(sent)),
      "assistant.google": ({ profile_id, check }) => google.status(profile_id, check ?? false),
      "assistant.setupGoogle": ({ profile_id }) => google.setup(profile_id),
      "assistant.addBrief": ({ profile_id, time, weekdays }) => brief.add(profile_id, time ?? null, weekdays ?? null),
      "assistant.addCheckIn": (p) => brief.addCheckIn(p.profile_id, p.times ?? null, p.weekdays ?? null, p.google ?? false),
      "assistant.briefFeedback": ({ profile_id, rating, kind, topic, text }) =>
        brief.feedback(profile_id, rating, { kind: kind ?? null, topic: topic ?? null, text: text ?? null }),
      "tasks.removeTracked": ({ id, ids }) => tracked.remove(id, ids).pipe(Effect.catchTag("TaskNotFound", taskNotFound)),
    })
  }),
)
