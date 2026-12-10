import { describe, expect, it } from "vite-plus/test"
import { HostId, ProfileId, ProjectId } from "@huntaway/contracts"
import { searchProjects, type SearchableProject } from "../../src/components/layout/projectSearch"
import { filterPlaceChoices, type FilterablePlaceChoice } from "../../src/components/layout/newTask/ProjectPicker"
import { DEFAULT_SHORTCUTS, shortcutTaken } from "../../src/shortcuts"

const makeProject = (overrides: { id: string; key: string; name: string; group_name?: string | null; profile_id?: string }): SearchableProject => ({
  id: ProjectId.make(overrides.id),
  host_id: HostId.make("local"),
  profile_id: ProfileId.make(overrides.profile_id ?? "p1"),
  name: overrides.name,
  key: overrides.key,
  repo_path: `/repos/${overrides.name.toLowerCase()}`,
  group_name: overrides.group_name ?? null,
})

describe("searchProjects", () => {
  const alpha = makeProject({ id: "a", key: "ALP", name: "Alpha Web", group_name: "Core" })
  const beta = makeProject({ id: "b", key: "BET", name: "Beta API", group_name: "Core" })
  const gamma = makeProject({ id: "g", key: "GAM", name: "Gamma Hidden" })
  const other = makeProject({ id: "o", key: "OTH", name: "Other Profile App", profile_id: "p2" })
  const all = [gamma, other, beta, alpha]

  const baseOpts = {
    activeProfile: "personal",
    profileOf: (p: SearchableProject) => (p.profile_id === "p2" ? "work" : "personal"),
    hostName: () => "local",
    isFavorite: (p: SearchableProject) => p.id === "b",
    isPinned: () => false,
    isHidden: (p: SearchableProject) => p.id === "g",
  }

  it("orders empty query with active profile visible favorites first, then active visible, then hidden, then other profiles", () => {
    const hits = searchProjects(all, "", baseOpts)
    expect(hits.map((h) => h.project.id)).toEqual(["b", "a", "g", "o"])
  })

  it("ranks exact key match above prefix and substring matches", () => {
    const shop = makeProject({ id: "s", key: "SHOP", name: "Online Store" })
    const shopfront = makeProject({ id: "sf", key: "SHOPF", name: "Shopfront" })
    const hits = searchProjects([shopfront, shop], "shop", baseOpts)
    expect(hits.map((h) => h.project.id)).toEqual(["s", "sf"])
  })

  it("matches by group, profile, and multi-word queries across fields", () => {
    expect(searchProjects(all, "core api", baseOpts).map((h) => h.project.id)).toEqual(["b"])
    expect(searchProjects(all, "work app", baseOpts).map((h) => h.project.id)).toEqual(["o"])
  })
})

describe("filterPlaceChoices", () => {
  const choices: FilterablePlaceChoice[] = [
    { kind: "project", value: "p:local:s", key: "SHOP", label: "Shop" },
    { kind: "project", value: "p:local:a", key: "API", label: "Billing API", group: "Backend" },
    { kind: "scratch", value: "scratch:local:p1", label: "No project (Default)", hint: "Scratch task" },
  ]

  it("filters by key, name, group, and scratch hint", () => {
    expect(filterPlaceChoices(choices, "api").map((c) => c.value)).toEqual(["p:local:a"])
    expect(filterPlaceChoices(choices, "backend").map((c) => c.value)).toEqual(["p:local:a"])
    expect(filterPlaceChoices(choices, "scratch").map((c) => c.value)).toEqual(["scratch:local:p1"])
  })
})

describe("shortcuts clash rules for project.search and task.new", () => {
  it("treats project.search and task.new as Anywhere shortcuts with no default clashes", () => {
    expect(DEFAULT_SHORTCUTS["project.search"]).toBe("g")
    expect(DEFAULT_SHORTCUTS["task.new"]).toBe("c")
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "g")).toBe("Search projects (Anywhere)")
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "c")).toBe("New task (Anywhere)")
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "n")).toBeNull()
  })
})
