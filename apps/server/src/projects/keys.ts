import { Effect } from "effect"
import { Invalid } from "@huntaway/contracts"
import { asciiLower, keyOwner, RESERVED } from "@huntaway/shared"
import type { KeyedProject } from "@huntaway/shared"

export { deriveKey, formerKeysAfter, keyOwner, newProjectKey, normalizeKey } from "@huntaway/shared"
export type { KeyedProject } from "@huntaway/shared"

const fail = (reason: string) => Effect.fail(new Invalid({ field: "key", reason }))

export const checkKey = (projects: ReadonlyArray<KeyedProject>, projectId: string | null, key: string): Effect.Effect<string, Invalid> => {
  const by = RESERVED[key]
  if (by !== undefined) return fail(`the key ${key} is used by ${by}; pick another`)
  if (key === "" || key.length > 10 || !/^[A-Za-z0-9]+$/.test(key)) return fail("the key must be 1 to 10 letters or digits")
  const other = keyOwner(projects, projectId, key)
  if (other === undefined) return Effect.succeed(key)
  return asciiLower(other.key) === asciiLower(key)
    ? fail(`the project "${other.name}" already has the key ${key}`)
    : fail(`the key ${key} was the project "${other.name}"'s, and its old task keys still use it`)
}
