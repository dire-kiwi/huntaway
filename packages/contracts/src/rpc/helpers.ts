import { Schema } from "effect"
import { Rpc } from "effect/rpc"
import { Conflict, External, Invalid, NotFound, Unavailable } from "../errors.ts"
import { RequiredScope, type Scope } from "../session.ts"

const withScope =
  (scope: Scope) =>
  <
    const Tag extends string,
    Payload extends Schema.Top | Schema.Struct.Fields = Schema.Void,
    Success extends Schema.Top = Schema.Void,
    Error extends Schema.Top = Schema.Never,
    const Stream extends boolean = false,
  >(
    tag: Tag,
    options?: { readonly payload?: Payload; readonly success?: Success; readonly error?: Error; readonly stream?: Stream },
  ): ReturnType<typeof Rpc.make<Tag, Payload, Success, Error, Stream>> =>
    Rpc.make(tag, options).annotate(RequiredScope, scope)

export const readRpc = withScope("read")
export const opRpc = withScope("operate")
export const gitRpc = withScope("git")
export const termRpc = withScope("terminal")
export const setRpc = withScope("settings")
export const adminRpc = withScope("admin")
export const linkRpc = withScope("link")

export const ErrNI = Schema.Union([NotFound, Invalid])
export const ErrNC = Schema.Union([NotFound, Conflict])
export const ErrNU = Schema.Union([NotFound, Unavailable])
export const ErrIC = Schema.Union([Invalid, Conflict])
export const ErrIU = Schema.Union([Invalid, Unavailable])
export const ErrCU = Schema.Union([Conflict, Unavailable])
export const ErrNIC = Schema.Union([NotFound, Invalid, Conflict])
export const ErrNIU = Schema.Union([NotFound, Invalid, Unavailable])
export const ErrNCU = Schema.Union([NotFound, Conflict, Unavailable])
export const ErrICU = Schema.Union([Invalid, Conflict, Unavailable])
export const ErrAll = Schema.Union([NotFound, Invalid, Conflict, Unavailable])
export const ErrNICE = Schema.Union([NotFound, Invalid, Conflict, External])
