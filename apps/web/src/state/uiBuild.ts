import { Effect, Layer } from "effect"
import { FetchHttpClient, HttpClient, HttpClientResponse } from "effect/http"
import { Atom } from "effect/reactivity"

// Which UI build the server serves (docs/plan/09-frontend.md, "An open tab detects a new build and offers a reload").

/** A page's entry scripts: each UI build gives them new hashed names. */
export function entryScripts(doc: Document): string {
  const scripts = [...doc.querySelectorAll<HTMLScriptElement>("script[type=module][src]")]
  return scripts.map((s) => s.getAttribute("src")).join(" ")
}

/** The UI build this page runs. */
export const loadedUiBuild: string = entryScripts(document)

/** The page's own origin, asked without the browser's cache. */
const pageRuntime = Atom.runtime(Layer.merge(FetchHttpClient.layer, Layer.succeed(FetchHttpClient.RequestInit, { cache: "no-store" })))

/** The UI build the server serves at `/` now ("" when it doesn't answer with a page). Refresh it to look again. */
export const servedUiBuildAtom = pageRuntime.atom(
  HttpClient.get("/").pipe(
    Effect.flatMap(HttpClientResponse.filterStatusOk),
    Effect.flatMap((res) => res.text),
    Effect.map((html) => entryScripts(new DOMParser().parseFromString(html, "text/html"))),
    Effect.orElseSucceed(() => ""),
  ),
)

/**
 * G6.3 (docs/plan/rust/06-switch.md): whether the server has the GPUI web build, which it serves to a page whose
 * `huntaway_ui` cookie says `gpui`: the `x-huntaway-ui-builds` header on its answer for `/` names the builds it has.
 * (Asking for the GPUI build's own file would log a 404 in the console of a server without it.)
 */
export const gpuiBuiltAtom = pageRuntime.atom(
  HttpClient.get("/").pipe(
    Effect.map((res) => (res.headers["x-huntaway-ui-builds"] ?? "").split(",").includes("gpui")),
    Effect.orElseSucceed(() => false),
  ),
)
