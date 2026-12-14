import { Context, Schema } from "effect"
import { RpcMiddleware } from "effect/rpc"
import { Forbidden, Unauthorized } from "./errors.ts"
import type { DeviceId, LinkId } from "./ids.ts"

export const Scope = Schema.Literals(["read", "operate", "git", "terminal", "settings", "admin", "link"])
export type Scope = typeof Scope.Type

export const boardScopes: ReadonlySet<Scope> = new Set<Scope>(["read", "operate", "git", "terminal", "settings", "admin"])

export interface SessionShape {
  readonly kind: "board" | "device" | "link"
  readonly scopes: ReadonlySet<Scope>
  readonly device_id: DeviceId | null
  readonly via_link: LinkId | null
}

export class Session extends Context.Service<Session, SessionShape>()("@huntaway/contracts/session") {}

export const RequiredScope = Context.Reference<Scope | null>("@huntaway/contracts/session/RequiredScope", { defaultValue: () => null })

export class Auth extends RpcMiddleware.Service<Auth, { provides: Session }>()("@huntaway/contracts/session/Auth", {
  error: Schema.Union([Unauthorized, Forbidden]),
  requiredForClient: true,
}) {}
