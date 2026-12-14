import { Option, Schema } from "effect"

export const AcpMcpServer = Schema.Union([
  Schema.Struct({
    type: Schema.Literal("http"),
    name: Schema.String,
    url: Schema.String,
    headers: Schema.Array(Schema.Struct({ name: Schema.String, value: Schema.String })),
  }),
  Schema.Struct({
    name: Schema.String,
    command: Schema.String,
    args: Schema.Array(Schema.String),
    env: Schema.Array(Schema.Struct({ name: Schema.String, value: Schema.String })),
  }),
])
export type AcpMcpServer = typeof AcpMcpServer.Type

export const ApprovedMcp = Schema.Record(Schema.String, Schema.Union([Schema.Literal("all"), Schema.Array(Schema.String)]))
export type ApprovedMcp = typeof ApprovedMcp.Type

export const isApprovedMcp = (approved: ApprovedMcp | undefined, server: string | null, tool: string | null): boolean => {
  if (approved === undefined || server === null || tool === null || !Object.hasOwn(approved, server)) return false
  const entry = approved[server]
  return entry === "all" || (Array.isArray(entry) && entry.includes(tool))
}

export const AcpSpec = Schema.Struct({
  cwd: Schema.String,
  program: Schema.String,
  args: Schema.Array(Schema.String),
  session_id: Schema.NullOr(Schema.String),
  model: Schema.NullOr(Schema.String),
  effort: Schema.NullOr(Schema.String),
  cheap_model: Schema.optionalKey(Schema.Boolean),
  mode: Schema.String,
  system_prompt: Schema.String,
  input: Schema.Boolean,
  requests_on_output: Schema.Boolean,
  mcp_servers: Schema.Array(AcpMcpServer),
  approved_mcp: Schema.optionalKey(ApprovedMcp),
})
export interface AcpSpec extends Schema.Schema.Type<typeof AcpSpec> {}

const decodeSpec = Schema.decodeUnknownOption(AcpSpec)
export const specFromJson = (v: unknown): AcpSpec | null => Option.getOrNull(decodeSpec(v))
