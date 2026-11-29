# The template guide

Copy these pages into `guide/` in your folder, copy `idea.md` once for each idea, and replace every `<…>`. Delete these
notes from what you publish: this file is not a page of the guide.

| File             | Page                                        | What it is for                                                                                                            |
| ---------------- | ------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `index.md`       | `index`                                     | The subject in a paragraph, a diagram of its parts, the objectives in short, the commit                                   |
| `idea.md`        | one per idea, such as `checks` or `drawing` | One idea: why it exists, how it works, the real code, a worked example, what trips people up, questions to check yourself |
| `walkthrough.md` | `walkthrough`                               | One thing followed from start to end, with each file it passes through                                                    |
| `exercises.md`   | `exercises`                                 | Things to do in the page's own editors, each with what checks it, and the final task                                      |

A page's name is its file's name without `.md` (letters, digits, `-` and `_`). Its title is its first `# heading`.

The order of the pages is the order you give `guide_publish` in `pages`: `index`, the idea pages in the order they are
best read, `walkthrough`, `exercises`.

A subject usually has two to five idea pages. If it needs more than six, it is probably two subjects.

For a subject that isn't a part of a project, the pages are the same. Where a page's notes ask for code, a path or
a commit, give what the skill's section "A subject that isn't a part of a project" says in its place: a passage or
figures from a source, the source's number and section, and on `index` the list of sources with the date you read
them. An editor there is on a file in your folder (`work:`).

The objectives are not a page: you register them with `learning_set`, and the board shows them beside the guide.

## The fences

A page is Markdown (GitHub's). Three fences are the board's own:

````md
```editor repo:src/chart/run.ts lines=40-62

```
````

A code editor on a file of the project's repository, opened at those lines, with the language server's hovers and
definitions. Use `work:<path>` for a file in your folder (an exercise's starter). It also takes `height=<lines>`,
`title="…"` and `readonly`. Leave the fence empty: the editor shows the file.

````md
```answer
The answer, in **Markdown**, with `path:line`.
```
````

An answer the reader opens when they have thought about the question.

````md
```mermaid
flowchart LR
  A --> B
```
````

A diagram.
