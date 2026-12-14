import { Context, Effect, Layer, Schema } from "effect"
import { LinkId, Timestamp } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, countOf, exec, firstOrNull, JsonColumn, NullableText, NullableTime, rowsOf, toJson } from "../platform/columns.ts"

export const LinkMode = Schema.Literals(["outbound", "inbound", "ssh", "reverse", "hub"])
export type LinkMode = typeof LinkMode.Type

export const SshTarget = Schema.Struct({ target: Schema.String, ssh_port: Schema.Int, remote_port: Schema.Int })
export interface SshTarget extends Schema.Schema.Type<typeof SshTarget> {}

export const LinkRow = Schema.Struct({
  id: LinkId,
  name: Schema.String,
  mode: LinkMode,
  url: NullableText,
  token: NullableText,
  ssh: JsonColumn(Schema.NullOr(SshTarget), null),
  uplink: Bit,
  mesh: Bit,
  last_seen: NullableTime,
  created_at: Timestamp,
})
export interface LinkRow extends Schema.Schema.Type<typeof LinkRow> {}

const COLUMNS = "id, name, mode, url, token, ssh, uplink, mesh, last_seen, created_at"
const readAll = rowsOf(LinkRow)
const readOne = firstOrNull(LinkRow)

export class LinkRepo extends Context.Service<LinkRepo>()("huntaway-server/hosts/LinkRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: readAll(sql.unsafe(`SELECT ${COLUMNS} FROM links ORDER BY created_at, id`)),
      get: (id: LinkId) => readOne(sql.unsafe(`SELECT ${COLUMNS} FROM links WHERE id = ?`, [id])),
      upsert: (link: {
        readonly id: LinkId
        readonly name: string
        readonly mode: LinkMode
        readonly url: string | null
        readonly token: string | null
        readonly ssh: SshTarget | null
        readonly now: Timestamp
      }) =>
        Effect.gen(function* () {
          const ssh = link.ssh === null ? null : yield* toJson(link.ssh)
          yield* link.mode === "inbound" || link.mode === "hub"
            ? sql`INSERT INTO links (id, name, mode, url, token, ssh, uplink, mesh, created_at)
                  VALUES (${link.id}, ${link.name}, ${link.mode}, ${link.url}, NULL, NULL, 0, ${link.mode === "inbound" ? 0 : 1}, ${link.now})
                  ON CONFLICT (id) DO UPDATE SET name = excluded.name`
            : link.mode === "reverse"
              ? sql`INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at)
                    VALUES (${link.id}, ${link.name}, 'reverse', NULL, NULL, NULL, 0, ${link.now})
                    ON CONFLICT (id) DO UPDATE SET name = excluded.name, mode = CASE WHEN links.mode = 'inbound' THEN 'reverse' ELSE links.mode END`
              : sql`INSERT INTO links (id, name, mode, url, token, ssh, uplink, created_at)
                    VALUES (${link.id}, ${link.name}, ${link.mode}, ${link.url}, ${link.token}, ${ssh}, 0, ${link.now})
                    ON CONFLICT (id) DO UPDATE SET name = excluded.name, mode = excluded.mode, url = excluded.url, token = excluded.token, ssh = excluded.ssh`
        }).pipe(exec),
      rename: (id: LinkId, name: string) => exec(sql`UPDATE links SET name = ${name} WHERE id = ${id}`),
      setUplink: (id: LinkId, uplink: boolean) => exec(sql`UPDATE links SET uplink = ${uplink ? 1 : 0} WHERE id = ${id}`),
      setMesh: (id: LinkId, mesh: boolean) => exec(sql`UPDATE links SET mesh = ${mesh ? 1 : 0} WHERE id = ${id}`),
      setToken: (id: LinkId, token: string) => exec(sql`UPDATE links SET token = ${token} WHERE id = ${id}`),
      setLastSeen: (id: LinkId, at: Timestamp) => exec(sql`UPDATE links SET last_seen = ${at} WHERE id = ${id}`),
      assistantHosts: Effect.orDie(
        Effect.map(
          sql<{ readonly id: string }>`SELECT DISTINCT assistant_host AS id FROM profiles WHERE assistant_host IS NOT NULL`,
          (rows) => new Set(rows.map((r) => LinkId.make(r.id))),
        ),
      ),
      delete: (id: LinkId) =>
        Effect.gen(function* () {
          yield* exec(sql`DELETE FROM links WHERE id = ${id}`)
          const n = yield* countOf(sql`SELECT COUNT(*) AS n FROM profiles WHERE assistant_host = ${id}`)
          yield* exec(sql`UPDATE profiles SET assistant_host = NULL WHERE assistant_host = ${id}`)
          return n
        }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
