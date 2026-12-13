import { Context, Effect, Layer, Option, Redacted, Schema } from "effect"
import { Agent, AgentConfigId, Timestamp } from "@huntaway/contracts"
import { Bit, countOf, encodeColumns, exec, firstRow, JsonColumn, NullableText, rowsOf, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { assistantAgentMoved } from "./assistantStart.ts"

export const AgentConfigRow = Schema.Struct({
  id: AgentConfigId,
  name: Schema.String,
  config_dir: Schema.String,
  agent: Agent,
  command: NullableText,
  show_usage: Bit,
  restart_window: Bit,
  api_url: NullableText,
  has_api_key: Bit,
  has_management_key: Bit,
  created_at: Timestamp,
})
export type AgentConfigRow = typeof AgentConfigRow.Type

const SELECT = `SELECT id, name, config_dir, agent, command, show_usage, restart_window, api_url, api_key IS NOT NULL AS has_api_key,
  management_key IS NOT NULL AS has_management_key, created_at FROM agent_configs`
const readRows = rowsOf(AgentConfigRow)
const readOne = firstRow(AgentConfigRow)

export type AgentConfigColumns = {
  readonly name?: string
  readonly config_dir?: string
  readonly agent?: Agent
  readonly command?: string | null
  readonly show_usage?: boolean
  readonly restart_window?: boolean
  readonly api_url?: string | null
  readonly api_key?: string | null
  readonly management_key?: string | null
}

export interface AgentConfigKeys {
  readonly api_key: Redacted.Redacted | null
  readonly management_key: Redacted.Redacted | null
}
const secret = (v: string | null | undefined) => (v == null ? null : Redacted.make(v))
const decodeIds = Schema.decodeUnknownEffect(JsonColumn(Schema.Array(Schema.String), []))

export class AgentConfigRepo extends Context.Service<AgentConfigRepo>()("huntaway-server/profiles/AgentConfigRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: readRows(sql.unsafe(`${SELECT} ORDER BY name COLLATE NOCASE, created_at`)),
      get: (id: AgentConfigId) => readOne(sql.unsafe(`${SELECT} WHERE id = ?`, [id])),
      insert: (id: AgentConfigId, createdAt: Timestamp, columns: AgentConfigColumns) =>
        Effect.flatMap(encodeColumns({ ...columns, id, created_at: createdAt }), (row) => exec(sql`INSERT INTO agent_configs ${sql.insert(row)}`)),
      update: (id: AgentConfigId, columns: AgentConfigColumns) =>
        Effect.flatMap(encodeColumns(columns), (row) =>
          Object.keys(row).length === 0 ? Effect.void : exec(sql`UPDATE agent_configs SET ${sql.update(row)} WHERE id = ${id}`),
        ),
      keys: (id: AgentConfigId): Effect.Effect<AgentConfigKeys> =>
        sql<{
          readonly api_key: string | null
          readonly management_key: string | null
        }>`SELECT api_key, management_key FROM agent_configs WHERE id = ${id}`.pipe(
          Effect.map((rows) => ({ api_key: secret(rows[0]?.api_key), management_key: secret(rows[0]?.management_key) })),
          Effect.orDie,
        ),
      byDir: (dir: string) =>
        sql<{
          readonly id: AgentConfigId
        }>`SELECT id FROM agent_configs WHERE config_dir = ${dir.trim()} AND agent = 'claude' ORDER BY created_at LIMIT 1`.pipe(
          Effect.map((rows) => Option.fromNullishOr(rows[0]?.id)),
          Effect.orDie,
        ),
      sessions: (id: AgentConfigId) => countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE claude_config_id = ${id} AND session_id IS NOT NULL`),
      running: (id: AgentConfigId) => countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE claude_config_id = ${id} AND running = 1`),
      delete: (id: AgentConfigId) =>
        Effect.gen(function* () {
          const agents = new Map(
            (yield* sql<{ readonly id: string; readonly agent: Agent }>`SELECT id, agent FROM agent_configs`).map((c) => [c.id, c.agent] as const),
          )
          yield* sql`DELETE FROM agent_configs WHERE id = ${id}`
          for (const p of yield* sql<{ readonly id: string; readonly ids: string; readonly assistant: string | null }>`
            SELECT id, claude_config_ids AS ids, assistant_config_id AS assistant FROM profiles`) {
            const list = yield* decodeIds(p.ids)
            if (!list.includes(id) && p.assistant !== id) continue
            const left = list.filter((x) => x !== id)
            yield* sql`UPDATE profiles SET claude_config_ids = ${yield* toJson(left)} WHERE id = ${p.id}`
            if (
              assistantAgentMoved(
                { claude_config_ids: list, assistant_config_id: p.assistant },
                { claude_config_ids: left, assistant_config_id: p.assistant === id ? null : p.assistant },
                agents,
              )
            )
              yield* sql`UPDATE profiles SET assistant_model = NULL, assistant_effort = NULL WHERE id = ${p.id}`
          }
          yield* sql`UPDATE profiles SET assistant_config_id = NULL WHERE assistant_config_id = ${id}`
          yield* sql`UPDATE profiles SET threads_config_id = NULL WHERE threads_config_id = ${id}`
          for (const p of yield* sql<{
            readonly id: string
            readonly ids: string
          }>`SELECT id, claude_config_ids AS ids FROM projects WHERE claude_config_ids IS NOT NULL`) {
            const list = yield* decodeIds(p.ids)
            if (!list.includes(id)) continue
            const rest = list.filter((x) => x !== id)
            yield* sql`UPDATE projects SET claude_config_ids = ${rest.length === 0 ? null : yield* toJson(rest)} WHERE id = ${p.id}`
          }
        }).pipe(Effect.orDie),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type AgentConfigRepoShape = (typeof AgentConfigRepo)["Service"]
