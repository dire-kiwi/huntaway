# The template guide

Copy these pages, rename `idea.mdx` once for each idea, and replace every `<…>`. Delete these notes from what you
publish: this file is not a page of the guide.

| File              | Page path                                   | What it is for                                                                                                        |
| ----------------- | ------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `index.mdx`       | `index`                                     | The subject in a paragraph, a diagram of its parts, the objectives in short, the commit                               |
| `idea.mdx`        | one per idea, such as `checks` or `drawing` | One idea: why it exists, how it works, real code, a worked example, what trips people up, questions to check yourself |
| `walkthrough.mdx` | `walkthrough`                               | One thing followed from start to end, naming each file it passes through                                              |
| `exercises.mdx`   | `exercises`                                 | Things to do with your hands, each with the command that says whether it worked                                       |
| `objectives.md`   | `objectives`                                | The objectives in full: the list the quiz works from                                                                  |

Order: `index`, the idea pages in the order they are best read, `walkthrough`, `exercises`, `objectives`. Give each page
`order:` in its frontmatter so the menu keeps that order.

A subject usually has two to five idea pages. If it needs more than six, it is probably two subjects.

The quiz adds a `record` page later. Don't write one.

For a subject that isn't a part of a project, the pages are the same. Where a page's notes ask for code, a path or
a commit, give what the skill's section "A subject that isn't a part of a project" says in its place: a passage or
figures from a source, the source's number and section, and on `index` the list of sources with the date you read
them.
