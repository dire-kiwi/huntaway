import { Option, Schema } from "effect"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import type { Space, SpaceState } from "@huntaway/contracts"

export const IMAGE_REVISION = 2
export const DESKTOP_USER = "cua"
export const SPACESD_PORT = 3211
export const NAME_PREFIX = "huntaway-space-"
export const LABEL = {
  host: "huntaway.host",
  name: "huntaway.space",
  claude: "huntaway.claude-config",
  codex: "huntaway.codex-config",
  direct: "huntaway.direct",
  created: "huntaway.created",
} as const
export const dockerfile = (base: string): string =>
  `FROM ${base}\nUSER root\nRUN npm install -g @anthropic-ai/claude-code @openai/codex && npm cache clean --force && ln -sf "$(npm prefix -g)/bin/claude" "$(npm prefix -g)/bin/codex" /usr/local/bin/\nLABEL huntaway.space-image="${IMAGE_REVISION}"\n`
export const imageTag = (base: string): string =>
  `huntaway-space:${IMAGE_REVISION}-${base.replace(/[^A-Za-z0-9_.-]+/gu, "_").replace(/^[._-]+/u, "")}`.slice(0, 128)
export const nameProblem = (name: string): string | null => {
  const n = name.trim()
  return n === ""
    ? "a Space needs a name"
    : n.length > 60
      ? "at most 60 characters"
      : Array.from(n, (ch) => ch.charCodeAt(0)).some((c) => c < 32)
        ? "no control characters"
        : null
}
export const isSpaceId = (id: string): boolean => /^[a-z0-9]{4,32}$/u.test(id)

export type RunSpec = {
  readonly id: string
  readonly name: string
  readonly image: string
  readonly hostId: string
  readonly token: string
  readonly direct: boolean
  readonly claude: AgentConfigId | null
  readonly codex: AgentConfigId | null
  readonly createdAt: string
}
export const runArgs = (s: RunSpec): ReadonlyArray<string> => [
  "run",
  "--detach",
  "--name",
  `${NAME_PREFIX}${s.id}`,
  "--hostname",
  `space-${s.id}`,
  "--shm-size=1g",
  "--restart=unless-stopped",
  "--add-host=host.docker.internal:host-gateway",
  "--env",
  `CUA_ENV_TOKEN=${s.token}`,
  "--publish",
  `${s.direct ? "" : "127.0.0.1:"}:${SPACESD_PORT}`,
  "--label",
  `${LABEL.host}=${s.hostId}`,
  "--label",
  `${LABEL.name}=${s.name.trim()}`,
  "--label",
  `${LABEL.direct}=${s.direct ? "1" : "0"}`,
  "--label",
  `${LABEL.created}=${s.createdAt}`,
  ...(s.claude === null ? [] : ["--label", `${LABEL.claude}=${s.claude}`]),
  ...(s.codex === null ? [] : ["--label", `${LABEL.codex}=${s.codex}`]),
  s.image,
]

export const Inspected = Schema.Struct({
  Name: Schema.String,
  Created: Schema.optional(Schema.String),
  State: Schema.Struct({
    Status: Schema.String,
    Running: Schema.optional(Schema.Boolean),
    StartedAt: Schema.optional(Schema.String),
    Error: Schema.optional(Schema.String),
  }),
  Config: Schema.Struct({
    Image: Schema.String,
    Env: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
    Labels: Schema.optional(Schema.NullOr(Schema.Record(Schema.String, Schema.String))),
  }),
  NetworkSettings: Schema.optional(
    Schema.Struct({
      Ports: Schema.optional(
        Schema.NullOr(
          Schema.Record(
            Schema.String,
            Schema.NullOr(Schema.Array(Schema.Struct({ HostIp: Schema.optional(Schema.String), HostPort: Schema.optional(Schema.String) }))),
          ),
        ),
      ),
    }),
  ),
})
export type Inspected = typeof Inspected.Type

const decodeInspect = Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Array(Inspected)))
export const parseInspect = (stdout: string): ReadonlyArray<Inspected> => Option.getOrElse(decodeInspect(stdout.trim() === "" ? "[]" : stdout), () => [])
export const cname = (c: Inspected): string => c.Name.replace(/^\//u, "")
export const spaceIdOf = (c: Inspected): string | null => (cname(c).startsWith(NAME_PREFIX) ? cname(c).slice(NAME_PREFIX.length) : null)
const labelOf = (c: Inspected, key: string): string | null => c.Config.Labels?.[key] ?? null
export const tokenOf = (c: Inspected): string | null => (c.Config.Env ?? []).find((v) => v.startsWith("CUA_ENV_TOKEN="))?.slice(14) ?? null
export const portOf = (c: Inspected): number | null => {
  const port = Number(c.NetworkSettings?.Ports?.[`${SPACESD_PORT}/tcp`]?.find((b) => (b.HostPort ?? "") !== "")?.HostPort ?? Number.NaN)
  return Number.isInteger(port) && port > 0 ? port : null
}
const STATES: Readonly<Record<string, SpaceState>> = { running: "running", created: "preparing", restarting: "preparing", dead: "failed" }
const asConfig = (v: string | null): AgentConfigId | null => (v === null || v === "" ? null : AgentConfigId.make(v))
export const toSpace = (c: Inspected, detail: string | null): Space | null => {
  const id = spaceIdOf(c)
  return id === null
    ? null
    : {
        id,
        name: labelOf(c, LABEL.name) ?? id,
        image: c.Config.Image,
        state: STATES[c.State.Status] ?? "stopped",
        detail: (c.State.Error !== undefined && c.State.Error !== "" ? c.State.Error : null) ?? detail,
        direct: labelOf(c, LABEL.direct) === "1",
        claude_config_id: asConfig(labelOf(c, LABEL.claude)),
        codex_config_id: asConfig(labelOf(c, LABEL.codex)),
        created_at: Timestamp.make(labelOf(c, LABEL.created) ?? c.Created ?? ""),
      }
}
export const parseStatusLines = (stdout: string): ReadonlyMap<string, string> =>
  new Map(
    stdout
      .split("\n")
      .map((l) => l.split("\t"))
      .flatMap(([name, status]) => (name && status !== undefined ? [[name, status] as const] : [])),
  )
