import { useAtomValue } from "@effect/atom-react"
import { assistantHome, assistantProjectOf, hostHas, isProfileAssistant, query, type AssistantHome, type HostProject, type QueryResult } from "@huntaway/client"
import { Capability, ProfileId, ProjectId } from "@huntaway/contracts"
import { AsyncResult, Atom } from "effect/reactivity"
import { useMemo } from "react"
import { useBoard } from "../../state/board"
import { useShallow } from "../boardHelpers"
import { resultError } from "../ui"

const NOWHERE: Atom.Atom<QueryResult<"assistant.get">> = Atom.make(AsyncResult.initial())

export function useAssistant(name: string): { taskId?: string | undefined; error?: string | undefined; missing: boolean; home?: AssistantHome | undefined } {
  const home = useAssistantHome(name)
  const [hostId, profileId] = [home?.hostId, home?.profileId]
  const known = useBoard((s) => Object.values(s.tasks).find((t) => isProfileAssistant(t) && t.host_id === hostId && t.profile_id === profileId)?.id)
  const asked = useAtomValue(hostId && profileId ? query("assistant.get", hostId, { profile_id: ProfileId.make(profileId), here: true }) : NOWHERE)
  return { taskId: known, error: resultError(asked) ?? undefined, missing: !home, home }
}

export function useProjectAssistant(project: HostProject | undefined): { taskId?: string | undefined; error?: string | undefined; unsupported: boolean } {
  const host = useBoard((s) => s.hosts.find((h) => h.id === project?.host_id))
  const supported = hostHas(host, Capability.projectAssistants)
  const known = useBoard(
    (s) => Object.values(s.tasks).find((t) => t.host_id === project?.host_id && project !== undefined && assistantProjectOf(t) === project.id)?.id,
  )
  const asked = useAtomValue(
    project && supported
      ? query("assistant.get", project.host_id, { profile_id: ProfileId.make(project.profile_id), project_id: ProjectId.make(project.id) })
      : NOWHERE,
  )
  return { taskId: known, error: resultError(asked) ?? undefined, unsupported: host !== undefined && !supported }
}

export function useAssistantHome(name: string): AssistantHome | undefined {
  const [hostId, profileId, unavailable] = useBoard(
    useShallow((s) => {
      const home = assistantHome(s.profiles, s.hosts, name)
      return [home?.hostId, home?.profileId, home?.unavailable] as const
    }),
  )
  return useMemo(
    () => (hostId ? { hostId, ...(profileId === undefined ? {} : { profileId }), ...(unavailable === undefined ? {} : { unavailable }) } : undefined),
    [hostId, profileId, unavailable],
  )
}

export const unavailableNote = (profile: string, hostName: string, why: NonNullable<AssistantHome["unavailable"]>): string =>
  why === "offline"
    ? `${profile}'s assistant runs on ${hostName}, which is offline. It's there again once the host reconnects.`
    : `${profile}'s assistant runs on ${hostName}, which has no ${profile} profile yet. Add one there in Settings → Profiles.`
