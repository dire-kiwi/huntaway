import type { McpServer, SeenTools, Skill, TaskSkill } from "@huntaway/contracts"
import { isRecord } from "../adapterSupport.ts"
import { frontmatter, isBoardServer } from "./validation.ts"

export interface SkillRow extends Skill {
  readonly source_path: string | null
  readonly dir?: string | undefined
}

export interface Inventory {
  readonly project: boolean
  readonly ownSkills: ReadonlyArray<SkillRow>
  readonly ownServers: ReadonlyArray<McpServer>
  readonly globalSkills: ReadonlyArray<SkillRow>
  readonly globalServers: ReadonlyArray<McpServer>
  readonly profileSwitches: Readonly<Record<string, boolean>>
  readonly projectSwitches: Readonly<Record<string, boolean>>
}

export interface Effective {
  readonly skills: ReadonlyArray<SkillRow>
  readonly servers: ReadonlyArray<McpServer>
}

export const GOOGLE_SERVER = "google"

export const switchedOn = (inv: Pick<Inventory, "profileSwitches" | "projectSwitches">, id: string): boolean =>
  (Object.hasOwn(inv.projectSwitches, id) ? inv.projectSwitches[id] : Object.hasOwn(inv.profileSwitches, id) ? inv.profileSwitches[id] : false) === true

export const effective = (inv: Inventory, extra: ReadonlyArray<string> = []): Effective => {
  const skills: Array<SkillRow> = inv.ownSkills.filter((s) => s.enabled)
  const servers: Array<McpServer> = inv.ownServers.filter((s) => s.enabled)
  for (const g of inv.globalSkills) if (g.enabled && switchedOn(inv, g.id) && !skills.some((s) => s.name === g.name)) skills.push(g)
  for (const g of inv.globalServers) {
    if (inv.project && g.name === GOOGLE_SERVER) continue
    if (g.enabled && switchedOn(inv, g.id) && !servers.some((s) => s.name === g.name)) servers.push(g)
  }
  if (extra.length > 0) {
    const more: Array<SkillRow> = [...inv.ownSkills, ...inv.globalSkills]
    for (const name of extra) {
      const i = more.findIndex((s) => (s.enabled || s.project_id !== null) && s.name === name)
      const found = more[i]
      if (found === undefined) continue
      const at = skills.findIndex((s) => s.name === name)
      if (at >= 0 && skills[at]?.id === found.id) continue
      more.splice(i, 1)
      if (at >= 0) skills[at] = found
      else skills.push(found)
    }
  }
  return { skills, servers }
}

export const boardSkillsOff = (inv: Inventory, on: ReadonlyArray<SkillRow>): ReadonlyArray<string> =>
  [...inv.ownSkills, ...inv.globalSkills].map((s) => s.name).filter((n) => !on.some((s) => s.name === n))

export const withBoardSkills = (
  found: ReadonlyArray<TaskSkill>,
  board: ReadonlyArray<Skill>,
  isCodex: boolean,
  disabled: ReadonlyArray<string>,
): ReadonlyArray<TaskSkill> => {
  let skills: Array<TaskSkill> = found.map((s) => ({ name: s.name, description: s.description }))
  for (const b of board) {
    if (!isCodex && frontmatter(b.content)?.user_invocable === false) {
      skills = skills.filter((s) => s.name !== b.name)
      continue
    }
    const at = skills.findIndex((s) => s.name === b.name)
    if (at >= 0) skills[at] = { name: b.name, description: b.description }
    else skills.push({ name: b.name, description: b.description })
  }
  skills = skills.filter((s) => !disabled.includes(s.name))
  skills.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
  return skills.filter((s, i) => i === 0 || skills[i - 1]?.name !== s.name)
}

export const lastRunSkills = (seen: SeenTools | null | undefined): ReadonlyArray<string> =>
  seen === null || seen === undefined ? [] : seen.skills.filter((s) => s.at === seen.at).map((s) => s.name)

export const reportedSkills = (seen: SeenTools | null | undefined, on: ReadonlyArray<Skill>, off: ReadonlyArray<string>): ReadonlyArray<string> => {
  const given = seen?.board_skills ?? []
  return lastRunSkills(seen).filter((n) => !(!on.some((s) => s.name === n) && (given.includes(n) || off.includes(n))))
}

export const SEEN_DAYS = 14

export interface InitTools {
  readonly skills?: unknown
  readonly mcp_servers?: unknown
}

const strOrNull = (v: unknown) => (typeof v === "string" ? v : null)

export const mergeSeen = (before: SeenTools | undefined, init: InitTools, board: ReadonlyArray<string>, at: string, cutoff: string): SeenTools => {
  const merge = <T extends { readonly name: string | null; readonly at: string }>(fresh: ReadonlyArray<T>, old: ReadonlyArray<T>): Array<T> => {
    const all = [...fresh]
    for (const o of old) if (o.at > cutoff && !all.some((v) => v.name === o.name)) all.push(o)
    return all.toSorted((a, b) => (a.name === b.name ? 0 : a.name === null ? -1 : b.name === null ? 1 : a.name < b.name ? -1 : 1))
  }
  const skills = (Array.isArray(init.skills) ? init.skills : []).filter((s): s is string => typeof s === "string").map((name) => ({ name, at }))
  const servers = (Array.isArray(init.mcp_servers) ? init.mcp_servers : [])
    .filter((s) => !(isRecord(s) && typeof s["name"] === "string" && isBoardServer(s["name"])))
    .map((s) => ({
      name: isRecord(s) ? strOrNull(s["name"]) : null,
      status: isRecord(s) ? strOrNull(s["status"]) : null,
      source: isRecord(s) ? strOrNull(s["source"]) : null,
      at,
    }))
  return { skills: merge(skills, before?.skills ?? []), mcp_servers: merge(servers, before?.mcp_servers ?? []), board_skills: board, at }
}

export const forgetSkill = (seen: Readonly<Record<string, SeenTools>>, name: string): Record<string, SeenTools> =>
  Object.fromEntries(
    Object.entries(seen).map(([key, s]) => [
      key,
      {
        skills: s.skills.filter((v) => v.name !== name),
        mcp_servers: s.mcp_servers,
        ...(s.board_skills === undefined ? {} : { board_skills: s.board_skills.filter((n) => n !== name) }),
        at: s.at,
      },
    ]),
  )
