import { Effect } from "effect"
import { HttpRouter, HttpServerResponse } from "effect/http"
import { LanguageServers } from "../lsp/LanguageServers.ts"

/**
 * `GET /api/lsp/<ticket>` (docs/plan/05-protocol.md, Plain HTTP; HE-137): a language server as a websocket, opened by
 * a ticket from `learning.languageServer` (a browser can't put the board token on a websocket). A text frame is one
 * message of the Language Server Protocol, either way. A bad ticket is answered before the upgrade.
 */
export const LspRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const servers = yield* LanguageServers
    yield* router.add("GET", "/api/lsp/:ticket", (request) =>
      Effect.gen(function* () {
        const ticket = (yield* HttpRouter.params)["ticket"] ?? ""
        return yield* servers.serve(ticket, request.upgrade).pipe(
          Effect.as(HttpServerResponse.empty()),
          Effect.catchTags({
            LspTicketInvalid: () => Effect.succeed(HttpServerResponse.jsonUnsafe({ error: "no such language server ticket, or it expired" }, { status: 403 })),
          }),
          Effect.orDie,
        )
      }),
    )
  }),
)
