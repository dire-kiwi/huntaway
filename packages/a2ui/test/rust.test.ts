import { ComponentContext, ComponentModel, DataContext, GenericBinder } from "@a2ui/web_core"
import { ExpressFormat, RendererState } from "@a2ui/agent"
import { describe, expect, it } from "@effect/vitest"
import { basicCatalog, basicComponent, boardCatalogs, boardTransform, errorText, rules, surfaceIdsOf, ThreadSurfaces } from "../src/express.ts"
import { PRESSES, SOURCES, THREADS, VALUES } from "./rust.cases.ts"

// The Rust port (apps/android/crates/a2ui) reads these files: the catalogs and rules as its data, and what this package
// makes of the cases as what it must make of them too. After a change here or to A2UI, `pnpm test -u` in this package
// writes them again, and `cargo test -p huntaway-a2ui` in apps/android says what the port has to follow.

const CRATE = "../../../apps/android/crates/a2ui"
const file = (name: string, value: unknown) => expect(`${JSON.stringify(value, null, 1)}\n`).toMatchFileSnapshot(`${CRATE}/${name}`)

const catalogs = boardCatalogs()

/** What one block's Express compiles to, on its own, and what the macros make of it. */
function compiled(source: string) {
  try {
    const parser = new ExpressFormat([...catalogs], { surfaceId: "s" }).createParser()
    const messages = parser.compile(source)
    try {
      return { source, messages, lowered: boardTransform()(messages) }
    } catch (e) {
      return { source, messages, lowered: errorText(e) }
    }
  } catch (e) {
    return { source, error: errorText(e) }
  }
}

/** What the state of a new thread says to a block that compiled. */
function applied(source: string) {
  try {
    const parser = new ExpressFormat([...catalogs], { surfaceId: "s" }).createParser()
    const state = new RendererState([...catalogs])
    parser.parseResponse(source, { state, wrapped: false })
    return { source, ok: true }
  } catch (e) {
    return { source, error: errorText(e) }
  }
}

describe("the Rust port's files", () => {
  it("has the board's catalogs", async () => {
    await file(
      "data/catalogs.json",
      catalogs.map((c) => ("toJson" in c && typeof c.toJson === "function" ? c.toJson() : null)),
    )
  })

  it("has the rules", async () => {
    await expect(rules(catalogs)).toMatchFileSnapshot(`${CRATE}/data/rules.md`)
  })

  it("compiles the same", async () => {
    await file("fixtures/compiled.json", SOURCES.map(compiled))
  })

  it("accepts the same", async () => {
    await file("fixtures/applied.json", SOURCES.map(applied))
  })

  it("keeps a thread's surfaces the same", async () => {
    const out = THREADS.map((steps) => {
      const t = new ThreadSurfaces({ render: [basicCatalog()], inference: catalogs, transform: boardTransform() })
      return steps.map((entries) => {
        t.sync(entries)
        const views = entries.flatMap((e) => (e.kind === "block" ? [t.block(e.key)] : []))
        const ids = surfaceIdsOf(views.flatMap((v) => (v?.ok === true ? v.surfaces.map((s) => ({ at: { surfaceId: s.id } })) : [])))
        return { entries, views, data: ids.map((id) => ({ id, data: t.surface(id)?.dataModel.get("/") })) }
      })
    })
    await file("fixtures/threads.json", out)
  })

  it("resolves the same", async () => {
    const out = VALUES.map(({ data, path, component, props }) => {
      const t = new ThreadSurfaces({ render: [basicCatalog()], inference: catalogs })
      t.sync([{ kind: "block", key: "k", source: 'surface("s")\nroot = Text("x")' }])
      const surface = t.surface("s")
      const api = basicComponent(component)
      if (surface === undefined || api === undefined) throw new Error(`no ${component}`)
      surface.dataModel.set("/", JSON.parse(JSON.stringify(data)))
      surface.componentsModel.addComponent(new ComponentModel("it", component, props))
      const binder = new GenericBinder<Record<string, unknown>>(new ComponentContext(surface, "it", path), api.schema)
      const seen = Object.fromEntries(Object.entries(binder.snapshot).filter(([, v]) => typeof v !== "function"))
      return { data, path, component, props, seen }
    })
    await file("fixtures/values.json", out)
  })

  it("sends the same", async () => {
    const out = PRESSES.map(({ data, path, action }) => {
      const t = new ThreadSurfaces({ render: [basicCatalog()], inference: catalogs })
      t.sync([{ kind: "block", key: "k", source: 'surface("s")\nroot = Text("x")' }])
      const surface = t.surface("s")
      if (surface === undefined) throw new Error("no surface")
      surface.dataModel.set("/", JSON.parse(JSON.stringify(data)))
      return { data, path, action, sent: new DataContext(surface, path).resolveAction(action) ?? null }
    })
    await file("fixtures/presses.json", out)
  })
})
