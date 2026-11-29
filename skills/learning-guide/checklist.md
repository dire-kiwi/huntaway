# Before you publish

Do each check. If one fails, fix the guide before you publish.

For a subject that isn't a part of a project, read "source" for "code", "link and section" for "path, lines and
commit", and "the source list and the date you read it" for "the commit". An editor is then on a file in your folder
(`work:`). The skill's section "A subject that isn't a part of a project" has the rest.

## Scope

- [ ] The user saw the outline and the objectives, and you made their corrections.
- [ ] The subject has five to nine objectives. If it has more, you proposed a split.

## Truth

- [ ] Each statement about behaviour comes from code that you read, or a command that you ran, in this session.
- [ ] Each excerpt in an ordinary fence is copied exactly, with its path, lines and the commit above it. Open three
      excerpts at random and compare them with the file at that commit (`git show <commit>:<path>`).
- [ ] Each output shown is the real output of a command that you ran. Nothing is "about what it would print".
- [ ] Each `path:line` reference points to the line it describes.
- [ ] The `index` page names the commit.
- [ ] Each "why" has a source (a design note, a task, a commit), or says that you didn't find one.

## The editors

- [ ] The code each section is about is in an editor on the real file (`repo:<path>`), with the lines that matter
      named (`lines=`). No editor is a whole file with nowhere to look.
- [ ] Open each editor's file and read the lines you named: they are the lines the text around the editor talks about.
- [ ] Each exercise's starter is a file in your folder (`work:<path>`), without its solution in it.
- [ ] Each editor's fence is empty.

## The reader

- [ ] Each page starts from what the thing does, not from where it is.
- [ ] Each page reads in about ten minutes (about 1,500 words).
- [ ] Each term is defined where it first appears.
- [ ] Each idea page has two or three "Check yourself" questions, with the answers in `answer` fences.
- [ ] Each exercise says what checks it, and the exercise doesn't change the repository.
- [ ] You ran each exercise's solution through its check, in a copy in your folder, or the exercise says that it can't
      be checked.

## The objectives

- [ ] Each objective starts with a verb the reader does, and two people would agree whether an answer shows it.
- [ ] Each objective has where it is in the code, at least two kinds, and is core or extra.
- [ ] Each objective with an applied kind (Predict, Fix, Write) names the command that checks it.
- [ ] The ids are `O1`, `O2`, …; ids from an earlier version keep their meaning.
- [ ] The `exercises` page ends with the final task, with the command that checks it.
- [ ] The short list on `index` and what you give `learning_set` agree.

## Publishing

- [ ] Each page is a `.md` file in `guide/` in your folder, and starts with its `# Title`.
- [ ] There are no `<…>` placeholders left, none of the template's notes, and no Docs components (`<Details>`,
      `<Callout>`).
- [ ] `guide_publish` was given the pages in reading order, and returned no warnings.
- [ ] For a guide that was published before: a passage with a question under it is still there, unless it was wrong.
