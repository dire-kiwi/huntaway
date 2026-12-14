import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdirSync } from "node:fs"
import { describe, test } from "vite-plus/test"
import { failure, gate, gitRepo, pick, routeRpc, success, withBoard } from "./harness.mjs"

const MODELS = [{ id: "gpt-5.5", name: "GPT-5.5", description: null, is_default: true, efforts: ["low", "medium", "high", "xhigh"], default_effort: null }]
const boom = failure({ _tag: "Invalid", field: "title", reason: "boom" })
const disabled = "document.querySelector('button[type=submit]').disabled"
const isModels = (r, c) => r.tag === "configs.models" && r.payload.id === c.id
const creates = (calls) => calls.filter((c) => c.tag === "tasks.create").length
const byDesc = async (ctx, desc, p = ctx.project) => (await ctx.tasksOf(p)).filter((t) => t.description === desc)
const openNew = (p, text, ...more) => [`goto /p/${p.id}`, "click New task", `type ${text}`, ...more]
const sameFanout = (tasks) => {
  assert.ok(tasks[0].fanout_id)
  assert.equal(new Set(tasks.map((t) => t.fanout_id)).size, 1)
}
const addConfig = (ctx, name, agent) => {
  const dir = `${ctx.server.dataDir}/${name}`
  mkdirSync(dir, { recursive: true })
  return ctx.rpc("configs.create", { config: { name, config_dir: dir, ...(agent ? { agent } : {}) } })
}
const failCreate = (page, n, extra) => {
  let c = 0
  return routeRpc(page, (r) => extra?.(r) ?? (r.tag === "tasks.create" && ++c === n ? boom : undefined))
}
const withShop = (configs, extras = {}) =>
  withBoard({
    seed: false,
    setup: async (c) => {
      c.configs = {}
      for (const [name, agent] of configs) c.configs[name] = await addConfig(c, name, agent)
      c.profile = await c.rpc("profiles.create", { profile: { name: "Default", claude_config_ids: Object.values(c.configs).map((x) => x.id) } })
      const add = (p) => c.rpc("projects.create", { project: { profile_id: c.profile.id, ...p } })
      c.project = await add({ name: "Shop", repo_path: gitRepo(`${c.server.dataDir}/shop`), key: "SHOP" })
      if (extras.plain) {
        mkdirSync(`${c.server.dataDir}/plain`)
        c.plain = await add({ name: "Plain", repo_path: `${c.server.dataDir}/plain`, key: "PL", use_worktrees: false })
      }
      if (extras.cart) {
        const dir = `${c.server.dataDir}/cart`
        mkdirSync(dir)
        execFileSync("git", ["init", "-q", dir])
        c.cart = await add({ name: "Cart", repo_path: dir, key: "CART", use_worktrees: false })
      }
    },
  })

describe("multiple models", () => {
  const ctx = withShop([["Claude"]], { plain: true, cart: true })

  test("several models make a task each from one prompt, and their cards and details say which is which", async () => {
    await ctx.open(async (ui) => {
      await ui.run(openNew(ctx.project, "Add a health check !opus !sonnet", "press Escape", "wait Makes 2 tasks from this prompt"))
      await ui.run(["gone Own git worktree", "press Control+Enter", "gone Reads as"])
      const tasks = await byDesc(ctx, "Add a health check")
      assert.deepEqual(tasks.map((t) => [t.model, t.use_worktree]).toSorted(), [
        ["opus", true],
        ["sonnet", true],
      ])
      sameFanout(tasks)
      const [opus, sonnet] = tasks.toSorted((a, b) => a.model.localeCompare(b.model))
      await ui.run([`wait [data-task="${opus.id}"] >> text=opus`, `wait [data-task="${sonnet.id}"] >> text=sonnet`])
      await ui.run([`goto /p/${ctx.project.id}?task=${opus.id}`, "wait Same prompt", `click css=aside button:has-text("SHOP-${sonnet.number}")`])
      await ui.run([`assert location.search.includes('${sonnet.id}')`])
    })
  })

  test("a model that couldn't be made stays in the text, and trying again makes it with the others", async () => {
    await ctx.open(async (ui) => {
      await failCreate(ui.page, 2)
      await ui.run(openNew(ctx.project, "Partial run !haiku !sonnet !fable", "press Escape", "wait Create 3 tasks", "press Control+Enter"))
      await ui.run(["wait boom", "assert document.querySelector('textarea').value === 'Partial run !sonnet !fable'"])
      await ui.run(["wait Create 2 tasks", "press Control+Enter", "gone Reads as"])
    })
    const tasks = await byDesc(ctx, "Partial run")
    assert.deepEqual(tasks.map((t) => t.model).toSorted(), ["fable", "haiku", "sonnet"])
    sameFanout(tasks)
  })

  test("a project that isn't a git repository takes one model", async () => {
    await ctx.open(async (ui) => {
      await ui.run(openNew(ctx.plain, "Try it !opus !sonnet", "press Escape", "wait isn't a git repository", `assert ${disabled}`))
      await ui.run(["press Space", "type /scratch", "press Space", "wait Create 2 scratch tasks", `assert !${disabled}`])
    })
  })

  test("one model, or none, makes one task as before", async () => {
    await ctx.open((ui) => ui.run(openNew(ctx.project, "Only one !opus", "press Escape", "wait Create task", "press Control+Enter", "gone Reads as")))
    const [task] = await byDesc(ctx, "Only one")
    assert.deepEqual([task.model, task.fanout_id ?? null], ["opus", null])
  })

  test("the last model left after a failure is still made with the others, in its own worktree", async () => {
    await ctx.open(async (ui) => {
      await failCreate(ui.page, 2)
      await ui.run(openNew(ctx.cart, "Retry check !opus !sonnet", "press Escape", "wait Create 2 tasks", "press Control+Enter"))
      await ui.run(["wait boom", "assert document.querySelector('textarea').value === 'Retry check !sonnet'"])
      await ui.run(["wait Makes the task left from this prompt, with CART-1, in its own worktree", "gone Own git worktree"])
      await ui.run(["press Control+Enter", "gone Reads as"])
    })
    const tasks = (await byDesc(ctx, "Retry check", ctx.cart)).toSorted((a, b) => a.number - b.number)
    assert.deepEqual(
      tasks.map((t) => [t.model, t.use_worktree]),
      [
        ["opus", true],
        ["sonnet", true],
      ],
    )
    sameFanout(tasks)
  })

  test("a group's documents made from one prompt are linked", async () => {
    await ctx.rpc("projects.update", { id: ctx.plain.id, patch: { group_name: "Team" } })
    const { host_id } = await ctx.rpc("host.info")
    await ctx.open(async (ui) => {
      await ui.run([`goto /g/${host_id}/Team`, "click New task", "type Group docs in:group /plan !opus !sonnet", "press Escape"])
      await ui.run(["wait Create 2 group tasks", "press Control+Enter", "gone Reads as"])
    })
    const plans = (await ctx.rpc("tasks.list", { filter: { _tag: "Projectless", profile_id: ctx.profile.id } })).filter((t) => t.description === "Group docs")
    assert.deepEqual(plans.map((t) => [t.labels.join(), t.model]).toSorted(), [
      ["plan", "opus"],
      ["plan", "sonnet"],
    ])
    sameFanout(plans)
  })
})

describe("codex discovery and efforts", () => {
  const ctx = withShop([["Claude"], ["Codex", "codex"]], { cart: true })
  const modelsAndFailure = (page, models = MODELS) => failCreate(page, 2, (r) => (isModels(r, ctx.configs.Codex) ? success(models) : undefined))

  async function runWhileHeld(route, prompt, waitText, trigger, releaseValue = MODELS) {
    await ctx.open(async (ui) => {
      const held = gate()
      const calls = await routeRpc(ui.page, (r) => route(r, held))
      await ui.run(openNew(ctx.project, prompt, waitText, trigger, "wait It's created once they're in"))
      assert.equal(creates(calls), 0)
      held.release(success(releaseValue))
      await ui.run(["gone Reads as"])
    })
  }

  test("a model named before its config's models are in waits for them", async () => {
    const hold = (r, h) => (isModels(r, ctx.configs.Codex) ? h.hold() : undefined)
    await runWhileHeld(hold, "Slow discovery !opus !gpt-5.5", "wait Loading Codex's models", "press Control+Enter")
    const tasks = await byDesc(ctx, "Slow discovery")
    assert.deepEqual(tasks.map((t) => [t.model, t.claude_config_id === ctx.configs.Codex.id]).toSorted(), [
      ["gpt-5.5", true],
      ["opus", false],
    ])
    sameFanout(tasks)
  })

  test("a model whose config's models couldn't be fetched isn't sent as text", async () => {
    await ctx.open(async (ui) => {
      const err = failure({ _tag: "Unavailable", what: "codex", reason: "codex isn't installed" })
      await routeRpc(ui.page, (r) => (isModels(r, ctx.configs.Codex) ? err : undefined))
      await ui.run(openNew(ctx.project, "No discovery !opus !gpt-5.5", "wait Couldn't load Codex's models", `assert ${disabled}`))
    })
    assert.equal((await byDesc(ctx, "No discovery")).length, 0)
  })

  test("after a failure, the rest are made from the same prompt and options", async () => {
    await ctx.open(async (ui) => {
      await modelsAndFailure(ui.page)
      await ui.run(openNew(ctx.project, "Effort retry !opus !gpt-5.5 ^max", "press Escape", "wait Create 2 tasks", "press Control+Enter"))
      await ui.run(["wait boom", "assert document.querySelector('textarea').value === 'Effort retry !gpt-5.5 ^max'"])
      await ui.run(["wait max effort", "press Control+Enter", "gone Reads as"])
    })
    const tasks = (await byDesc(ctx, "Effort retry")).toSorted((a, b) => a.number - b.number)
    assert.deepEqual(
      tasks.map((t) => [t.model, t.effort]),
      [
        ["opus", "max"],
        ["gpt-5.5", null],
      ],
    )
    sameFanout(tasks)
  })

  test("an effort for a Codex harness waits for its models", async () => {
    const hold = (r, h) => (isModels(r, ctx.configs.Codex) ? h.hold() : undefined)
    await runWhileHeld(hold, "Default discovery !opus !codex ^max", "wait Loading Codex's models, to see whether it takes max effort", "click Create 2 tasks")
    const tasks = await byDesc(ctx, "Default discovery")
    assert.deepEqual(tasks.map((t) => [t.model, t.effort]).toSorted(), [
      [null, null],
      ["opus", "max"],
    ])
  })

  test("the rest of a set are made as part of it after the dialog is closed and opened again", async () => {
    await ctx.open(async (ui) => {
      await modelsAndFailure(ui.page)
      await ui.run(openNew(ctx.cart, "Reopen retry !opus !gpt-5.5 ^max", "press Escape", "wait Create 2 tasks", "press Control+Enter"))
      await ui.run(["wait boom", "click Cancel", "gone Reads as", `goto /p/${ctx.cart.id}`, "click New task"])
      await ui.run(["assert document.querySelector('textarea').value === 'Reopen retry !gpt-5.5 ^max'"])
      await ui.run(["wait Makes the task left from this prompt, with CART-1, in its own worktree", "wait max effort", "press Control+Enter", "gone Reads as"])
    })
    const tasks = (await byDesc(ctx, "Reopen retry", ctx.cart)).toSorted((a, b) => a.number - b.number)
    assert.deepEqual(
      tasks.map((t) => [t.model, t.effort, t.use_worktree]),
      [
        ["opus", "max", true],
        ["gpt-5.5", null, true],
      ],
    )
    sameFanout(tasks)
  })

  test("an effort is checked against the model a default-model harness inherits", async () => {
    await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { default_model: "gpt-5.4-mini" } })
    try {
      const models = [
        { ...MODELS[0], default_effort: "medium" },
        { id: "gpt-5.4-mini", name: "GPT-5.4 mini", description: null, is_default: false, efforts: ["low", "medium", "high"], default_effort: "medium" },
      ]
      await ctx.open(async (ui) => {
        await routeRpc(ui.page, (r) => (isModels(r, ctx.configs.Codex) ? success(models) : undefined))
        await ui.run(openNew(ctx.project, "Inherited model /scratch !opus !codex ^xhigh", "press Escape", "wait Create 2 scratch tasks"))
        await ui.run(["press Control+Enter", "gone Reads as"])
      })
      const tasks = await byDesc(ctx, "Inherited model")
      assert.deepEqual(tasks.map((t) => [t.model, t.effort, t.claude_config_id === ctx.configs.Codex.id]).toSorted(), [
        [null, null, true],
        ["opus", "xhigh", false],
      ])
    } finally {
      await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { default_model: null } })
    }
  })

  test("family aliases autocomplete and create tasks with the latest model and its effort", async () => {
    const ids = ["gpt-6-sol", "gpt-6.1-sol", "gpt-6-astra", "gpt-6.1-terra", "gpt-6-luna"]
    const models = ids.map((id) => ({ ...MODELS[0], id, name: id, is_default: id === ids[0], efforts: ["low", "max"] }))
    for (const [alias, model] of [
      ["sol", ids[1]],
      ["astra", ids[2]],
      ["terra", ids[3]],
      ["luna", ids[4]],
    ]) {
      await ctx.open(async (ui) => {
        await routeRpc(ui.page, (r) => (isModels(r, ctx.configs.Codex) ? success(models) : undefined))
        await ui.run(openNew(ctx.project, `Alias ${alias} /scratch !${alias}`, `wait latest · ${model}`, "press Tab"))
        await ui.run([
          `assert document.querySelector('textarea').value.includes('!${alias} ')`,
          "type ^max",
          "press Escape",
          "press Control+Enter",
          "gone Reads as",
        ])
      })
      const tasks = await byDesc(ctx, `Alias ${alias}`)
      assert.deepEqual([tasks.length, tasks[0].model, tasks[0].effort, tasks[0].claude_config_id], [1, model, "max", ctx.configs.Codex.id])
    }
  })

  test("an alias waits for an earlier Codex config that may offer a different latest version", async () => {
    const earlier = await addConfig(ctx, "Earlier", "codex")
    const { Claude, Codex } = ctx.configs
    await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { claude_config_ids: [Claude.id, earlier.id, Codex.id] } })
    try {
      const route = (r, h) => (isModels(r, Codex) ? success([{ ...MODELS[0], id: "gpt-6.1-sol" }]) : isModels(r, earlier) ? h.hold() : undefined)
      await runWhileHeld(route, "Alias ordering /scratch !sol", "wait text=/Loading .*Earlier.*'s models/", "press Control+Enter", [
        { ...MODELS[0], id: "gpt-6-sol" },
      ])
      const [task] = await byDesc(ctx, "Alias ordering")
      assert.deepEqual([task.model, task.claude_config_id], ["gpt-6-sol", earlier.id])
    } finally {
      await ctx.rpc("profiles.update", { id: ctx.profile.id, patch: { claude_config_ids: [Claude.id, Codex.id] } })
    }
  })
})

describe("multiple codex configs", () => {
  const ctx = withShop([["Work", "codex"], ["Personal", "codex"], ["Claude"]])
  const cfgModels = [{ ...MODELS[0], efforts: ["low", "medium", "high"], default_effort: "medium" }]

  test("a model two configs have is the picked one's even when another's models come in first", async () => {
    await ctx.open(async (ui) => {
      const held = gate()
      const calls = await routeRpc(ui.page, (r) =>
        isModels(r, ctx.configs.Work) ? held.hold() : isModels(r, ctx.configs.Personal) ? success(cfgModels) : undefined,
      )
      await ui.run(openNew(ctx.project, "Before loading !gpt-5.5 !opus", "wait text=/Loading .*Work.*'s models/", "press Control+Enter"))
      await ui.run(["wait It's created once they're in"])
      assert.equal(creates(calls), 0)
      held.release(success(cfgModels))
      await ui.run(["gone Reads as"])
    })
    assert.equal((await byDesc(ctx, "Before loading")).find((t) => t.model === "gpt-5.5").claude_config_id, ctx.configs.Work.id)
  })

  test("if the picked config's models can't be fetched, a model another config has waits to be named with its config", async () => {
    await ctx.open(async (ui) => {
      const down = failure({ _tag: "Unavailable", what: "codex", reason: "signed out" })
      await routeRpc(ui.page, (r) => (isModels(r, ctx.configs.Work) ? down : isModels(r, ctx.configs.Personal) ? success(cfgModels) : undefined))
      await ui.run(openNew(ctx.project, "Work down !gpt-5.5 !opus", "wait Couldn't load Work's models", "wait !gpt-5.5.personal", `assert ${disabled}`))
      await ui.run(["press Control+a", "type Work down !gpt-5.5.personal !opus", "press Escape", "gone Couldn't load Work's models"])
      await ui.run(["press Control+Enter", "gone Reads as"])
    })
    assert.equal((await byDesc(ctx, "Work down")).find((t) => t.model === "gpt-5.5").claude_config_id, ctx.configs.Personal.id)
  })

  test("a failed model load clears queued submit so switching projects doesn't create tasks unasked", async () => {
    const zebra = await ctx.rpc("projects.create", {
      project: { profile_id: ctx.profile.id, name: "Zebra", repo_path: gitRepo(`${ctx.server.dataDir}/zebra`), key: "ZEB" },
    })
    await ctx.rpc("projects.update", { id: zebra.id, patch: { claude_config_ids: [ctx.configs.Personal.id, ctx.configs.Claude.id] } })
    await ctx.open(async (ui) => {
      const held = gate()
      const down = failure({ _tag: "Unavailable", what: "codex", reason: "signed out" })
      const calls = await routeRpc(ui.page, (r) =>
        isModels(r, ctx.configs.Work) ? held.hold() : isModels(r, ctx.configs.Personal) ? success(cfgModels) : undefined,
      )
      await ui.run([
        `goto /profile/${encodeURIComponent(ctx.profile.name)}`,
        "click New task",
        "click css=textarea",
        "type Probe !gpt-5.5 !opus",
        "wait text=/Loading .*Work.*'s models/",
        "press Control+Enter",
        "wait It's created once they're in",
      ])
      held.release(down)
      await ui.run(["wait Couldn't load Work's models", "gone It's created once they're in"])
      await pick(ui.page.getByRole("combobox", { name: "Project" }), { label: /Zebra/ })
      await ui.run(["gone Couldn't load Work's models", "sleep 200", "wait Create 2 tasks"])
      assert.equal(creates(calls), 0)
    })
    assert.deepEqual([await byDesc(ctx, "Probe", ctx.project), await byDesc(ctx, "Probe", zebra)], [[], []])
  })
})
