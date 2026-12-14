import { Context, Effect, Layer, Option, Redacted, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { SignIn } from "@huntaway/contracts"
import type { ProfileId, Timestamp } from "@huntaway/contracts"
import { exec, firstRow, rowsOf } from "../platform/columns.ts"

export type SignInRow = {
  readonly id: string
  readonly profile_id: ProfileId
  readonly origin: string
  readonly login_url: string
  readonly username: string
  readonly password: Redacted.Redacted
  readonly label: string | null
  readonly at: Timestamp
}
export type SignInSet = {
  readonly page?: { readonly origin: string; readonly login_url: string } | undefined
  readonly username?: string | undefined
  readonly password?: Redacted.Redacted | undefined
  readonly label?: string | null | undefined
  readonly at: Timestamp
}

const signIns = rowsOf(SignIn)
const oneSignIn = firstRow(SignIn)
const onePassword = firstRow(Schema.Struct({ password: Schema.String }))
const COLS = "id, profile_id, origin, login_url, username, label, created_at, updated_at, last_used_at"

export class SignInRepo extends Context.Service<SignInRepo>()("huntaway-server/spaces/SignInRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const cols = sql.literal(COLS)
    return {
      list: (profile: ProfileId | null) =>
        signIns(
          profile === null
            ? sql`SELECT ${cols} FROM sign_ins ORDER BY origin, username`
            : sql`SELECT ${cols} FROM sign_ins WHERE profile_id = ${profile} ORDER BY origin, username`,
        ),
      get: (id: string) => oneSignIn(sql`SELECT ${cols} FROM sign_ins WHERE id = ${id}`),
      forOrigin: (profile: ProfileId, origin: string) =>
        signIns(sql`SELECT ${cols} FROM sign_ins WHERE profile_id = ${profile} AND origin = ${origin} ORDER BY username`),
      password: (id: string) =>
        Effect.map(
          onePassword(sql`SELECT password FROM sign_ins WHERE id = ${id}`),
          Option.map((r) => Redacted.make(r.password, { label: "password" })),
        ),
      insert: ({ at, password, ...r }: SignInRow) =>
        exec(sql`INSERT INTO sign_ins ${sql.insert({ ...r, password: Redacted.value(password), created_at: at, updated_at: at })}`),
      update: (id: string, set: SignInSet) =>
        sql<{
          readonly id: string
        }>`UPDATE sign_ins SET origin = COALESCE(${set.page?.origin ?? null}, origin), login_url = COALESCE(${set.page?.login_url ?? null}, login_url),
            username = COALESCE(${set.username ?? null}, username), password = COALESCE(${set.password === undefined ? null : Redacted.value(set.password)}, password),
            label = CASE WHEN ${set.label === undefined ? 0 : 1} = 1 THEN ${set.label ?? null} ELSE label END, updated_at = ${set.at} WHERE id = ${id} RETURNING id`.pipe(
          Effect.map((rows) => rows.length > 0),
          Effect.orDie,
        ),
      used: (id: string, at: Timestamp) => exec(sql`UPDATE sign_ins SET last_used_at = ${at} WHERE id = ${id}`),
      remove: (id: string) =>
        sql<{ readonly id: string }>`DELETE FROM sign_ins WHERE id = ${id} RETURNING id`.pipe(
          Effect.map((rows) => rows.length > 0),
          Effect.orDie,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
