//! The demo board's documents (apps/server/src/lifecycle/Demo.ts `DOCUMENTS`), byte for byte: a diagram, a plan and an
//! artifact, each kept as its task's first version. In Rust rather than as files, which the formatter would change.

/// `diagram.mmd`.
pub const DIAGRAM: &str = r##"---
title: A task's way across the board
---
flowchart TD
    todo["To do"] -->|Start| progress["In progress"]
    progress -->|"the agent asks"| attention["Needs attention"]
    attention -->|"you reply"| progress
    progress -->|"turn ends"| review["In review"]
    review -->|"you ask for changes"| progress
    review -->|"you approve"| merge["Ready for merge"]
    merge -->|"the agent merges"| done["Done"]
"##;

/// `plan.html`.
pub const PLAN: &str = r##"<h1>Dark mode</h1>
<p class="sub">A sample plan. Reply in the task to change it; each turn keeps a version.</p>

<div class="callout"><strong>In short:</strong> the site follows the system's light or dark setting, and a toggle in the header overrides it. Colours move into CSS custom properties, so the dark palette is one more set of values.</div>

<h2>Goal</h2>
<table>
  <thead><tr><th>Question</th><th>Answer</th></tr></thead>
  <tbody>
    <tr><td class="n">Default</td><td>Follows <code>prefers-color-scheme</code>.</td></tr>
    <tr><td class="n">Override</td><td>A toggle in the header, remembered in local storage. <span class="pill ok">decided</span></td></tr>
    <tr><td class="n">Out of scope</td><td>Per-page themes, and a theme editor. <span class="pill grey">later</span></td></tr>
  </tbody>
</table>

<h2>How it works today</h2>
<ul>
  <li><code>styles/site.css</code>: every colour is written out where it's used.</li>
  <li><code>components/Header.tsx</code>: the header, where the toggle goes.</li>
</ul>

<h2>Approach</h2>
<div class="grid2">
  <div class="card"><h4>CSS custom properties <span class="pill ok">chosen</span></h4>Colours move into variables, with a dark set under <code>prefers-color-scheme: dark</code>. The toggle sets <code>data-theme</code> on the root element.</div>
  <div class="card"><h4>A second stylesheet <span class="pill grey">not chosen</span></h4>Swapping whole stylesheets doubles what has to be kept in step, and flashes on load.</div>
</div>
<ia-diagram>
<pre>flowchart LR
  system["System setting"] --> toggle["Header toggle"] --> theme["data-theme"]
</pre>
</ia-diagram>

<h2>Steps</h2>
<ol class="steps">
  <li><strong>Move every colour into custom properties</strong> One variable per role (background, text, accent). <span class="meta">Result: no visible change yet.</span></li>
  <li><strong>Add the dark palette</strong> Check contrast against <span class="pill info">WCAG AA</span>. <span class="meta">Result: the site follows the system setting.</span></li>
  <li><strong>Add the header toggle</strong> Remember its setting in local storage. <span class="meta">Result: the setting can be overridden.</span></li>
</ol>
<h3>The toggle</h3>
<ia-html><template>
  <style>
    .toggle { display: inline-flex; gap: 2px; padding: 3px; border: 1px solid var(--line-strong); border-radius: 999px; background: var(--panel-2); }
    button { border: 0; border-radius: 999px; padding: 4px 14px; background: none; color: var(--muted); font: 13px var(--font-sans); cursor: pointer; }
    button.on { background: var(--accent); color: white; }
  </style>
  <div class="toggle"><button onclick="pick(this)">Light</button><button class="on" onclick="pick(this)">System</button><button onclick="pick(this)">Dark</button></div>
  <script>
    function pick(b) { document.querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b)); }
  </script>
</template></ia-html>

<h2>Risks</h2>
<div class="callout warn"><strong>Embeds:</strong> third-party widgets with their own colours won't follow the theme.</div>

<h2>Open questions</h2>
<ia-question name="toggle-choices" type="radio" title="Which choices should the toggle offer?">
  <option value="three" selected>Light, system and dark</option>
  <option value="two">Only light and dark</option>
</ia-question>
<ia-question name="pages" type="checkbox" title="Which pages get the dark palette first?" other>
  <option value="home" selected>Home</option>
  <option value="docs">Docs</option>
  <option value="blog">Blog</option>
</ia-question>
<ia-question name="notes" type="textarea" title="Anything else the plan should cover?" placeholder="Optional"></ia-question>
"##;

/// `artifact.html`.
pub const ARTIFACT: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Release notes</title>
<style>
  body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: #f4f3ef; font: 15px/1.5 system-ui, sans-serif; color: #1f1f1c; }
  .card { width: min(420px, 90vw); background: #fff; border-radius: 16px; padding: 28px; box-shadow: 0 10px 30px rgba(0,0,0,.08); }
  .tag { display: inline-block; font-size: 12px; font-weight: 600; letter-spacing: .04em; color: #3b5bdb; background: #edf2ff; border-radius: 999px; padding: 3px 10px; }
  h1 { font-size: 22px; margin: 12px 0 16px; }
  li { margin: 10px 0; }
  li b { display: block; }
  li span { color: #6b6b66; }
</style>
</head>
<body>
  <div class="card">
    <span class="tag">Version 2.0</span>
    <h1>What's new</h1>
    <ul>
      <li><b>Plans</b><span>An agent writes an HTML plan you iterate on together.</span></li>
      <li><b>Artifacts</b><span>Designed pages kept on the board, not uploaded anywhere.</span></li>
      <li><b>Diagrams</b><span>Mermaid diagrams, drawn from the real code.</span></li>
    </ul>
  </div>
</body>
</html>
"##;
