import { scheduleTask } from "@effect/atom-react"
import { AtomRegistry } from "effect/reactivity"

export const registry: AtomRegistry.AtomRegistry = AtomRegistry.make({ scheduleTask, defaultIdleTTL: 400 })
