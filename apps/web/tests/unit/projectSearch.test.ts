import { describe, expect, it } from "vite-plus/test"
import { HostId, ProfileId, ProjectId } from "@huntaway/contracts"
import { searchProjects, type SearchableProject } from "../../src/components/layout/projectSearch"
import { filterPlaceChoices, type FilterablePlaceChoice } from "../../src/components/layout/newTask/ProjectPicker"
import { DEFAULT_SHORTCUTS, shortcutTaken } from "../../src/shortcuts"

const makeProject = (id: string, key: string, name: string, extra: { group_name?: string | null; profile_id?: string } = {}): SearchableProject => ({
  id: ProjectId.make(id),
  host_id: HostId.make("local"),
  profile_id: ProfileId.make(extra.profile_id ?? "p1"),
  name,
  key,
  repo_path: `/repos/${name.toLowerCase()}`,
  group_name: extra.group_name ?? null,
})

describe("searchProjects", () => {
  const all = [
    makeProject("g", "GAM", "Gamma Hidden"),
    makeProject("o", "OTH", "Other Profile App", { profile_id: "p2" }),
    makeProject("b", "BET", "Beta API", { group_name: "Core" }),
    makeProject("a", "ALP", "Alpha Web", { group_name: "Core" }),
  ]
  const opts = {
    activeProfile: "personal",
    profileOf: (p: SearchableProject) => (p.profile_id === "p2" ? "work" : "personal"),
    hostName: () => "local",
    isFavorite: (p: SearchableProject) => p.id === "b",
    isPinned: () => false,
    isHidden: (p: SearchableProject) => p.id === "g",
  }

  it("orders empty query with active profile visible favorites first, then active visible, then hidden, then other profiles", () => {
    expect(searchProjects(all, "", opts).map((h) => h.project.id)).toEqual(["b", "a", "g", "o"])
  })

  it("ranks exact key match above prefix and substring matches", () => {
    const list = [makeProject("sf", "SHOPF", "Shopfront"), makeProject("s", "SHOP", "Online Store")]
    expect(searchProjects(list, "shop", opts).map((h) => h.project.id)).toEqual(["s", "sf"])
  })

  it("matches by group, profile, and multi-word queries across fields", () => {
    expect(searchProjects(all, "core api", opts).map((h) => h.project.id)).toEqual(["b"])
    expect(searchProjects(all, "work app", opts).map((h) => h.project.id)).toEqual(["o"])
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
    expect([DEFAULT_SHORTCUTS["project.search"], DEFAULT_SHORTCUTS["task.new"]]).toEqual(["g", "c"])
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "g")).toBe("Search projects (Anywhere)")
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "c")).toBe("New task (Anywhere)")
    expect(shortcutTaken(DEFAULT_SHORTCUTS, "search", "n")).toBeNull()
  })
})
