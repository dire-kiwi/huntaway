import { Deferred, Effect, Option, Redacted } from "effect"
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http"
import { LinkConnections } from "../hosts/LinkConnections.ts"
import { acceptWith } from "../hosts/pipe.ts"
import { Identity } from "../platform/Identity.ts"
import { bearer, sameSecret } from "../rpc/AuthLive.ts"

/**
 * `GET /api/link/stream/<id>` (docs/plan/05-protocol.md, Plain HTTP): a host that dialled in answering the hub's request
 * for one more socket (or a host that dials this one, on the link it attached back on). The hub token (or this host's
 * board token) and a pending request's id are the auth, checked before the upgrade; the socket is
 * handed to whoever asked and kept until they are done with it.
 */
export const LinkStreamRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const connections = yield* LinkConnections
    const identity = yield* Identity
    const hubToken = Redacted.value(identity.hubToken)
    yield* router.add(
      "GET",
      "/api/link/stream/:id",
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest
        const given = bearer(request.headers["authorization"])
        // The hub token (a host that dialled in), or this host's own (a host it dials, answering on the link it attached
        // back on, HE-46).
        if (given === null || !(sameSecret(given, hubToken) || sameSecret(given, Redacted.value(identity.token))))
          return HttpServerResponse.jsonUnsafe({ error: "unauthorized" }, { status: 401 })
        const params = yield* HttpRouter.params
        const waiting = yield* connections.arrived(params["id"] ?? "")
        if (Option.isNone(waiting)) return HttpServerResponse.jsonUnsafe({ error: "no such request for a socket" }, { status: 404 })
        const end = yield* acceptWith({ compress: waiting.value.compress })
        const done = yield* Deferred.make<void>()
        yield* Deferred.succeed(waiting.value.handoff, { end, done })
        yield* Deferred.await(done)
        return HttpServerResponse.empty()
      }).pipe(Effect.catchTag("HttpServerError", () => Effect.succeed(HttpServerResponse.empty({ status: 400 })))),
    )
  }),
)
