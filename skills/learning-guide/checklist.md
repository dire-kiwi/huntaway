# Before you publish

Do each check. If one fails, fix the guide before you publish.

For a subject that isn't a part of a project, read "source" for "code", "link and section" for "path, lines and
commit", and "the source list and the date you read it" for "the commit". The slug is then `learning-<subject>`, the
label `learning` and the folder `Learning`. The skill's section "A subject that isn't a part of a project" has the
rest.

## Scope

- [ ] The user saw the outline and the objectives, and you made their corrections.
- [ ] The subject has five to nine objectives. If it has more, you proposed a split.

## Truth

- [ ] Each statement about behaviour comes from code that you read, or a command that you ran, in this session.
- [ ] Each excerpt is copied exactly, with its path, lines and the commit above it. Open three excerpts at random and
      compare them with the file at that commit (`git show <commit>:<path>`).
- [ ] Each output shown is the real output of a command that you ran. Nothing is "about what it would print".
- [ ] Each `path:line` reference points to the line it describes.
- [ ] The `index` page names the commit.
- [ ] Each "why" has a source (a design note, a task, a commit), or says that you didn't find one.

## The reader

- [ ] Each page starts from what the thing does, not from where it is.
- [ ] Each page reads in about ten minutes (about 1,500 words including code).
- [ ] Each term is defined where it first appears.
- [ ] Each idea page has two or three "Check yourself" questions, with the answers in `<Details>`.
- [ ] Each exercise has a command that says whether it worked, and the exercise doesn't change the repository.
- [ ] You ran each exercise's solution through its check command, or the exercise says that it can't be checked.

## The objectives

- [ ] Each objective starts with a verb the reader does, and two people would agree whether an answer shows it.
- [ ] Each objective has "where in the code", at least two kinds, and is core or extra.
- [ ] Each objective with an applied kind (Predict, Fix, Write) names the command that checks it.
- [ ] The ids are `O1`, `O2`, …; ids from an earlier version keep their meaning.
- [ ] The `objectives` page has the final task, with the command that checks it.
- [ ] The short list on `index` and the table on `objectives` agree.

## Publishing

- [ ] The slug is `learning-<project>-<subject>`, the same as the earlier versions.
- [ ] The labels are `learning` and the project's name. The folder is the project's name.
- [ ] For a new version: you read the latest pages first and kept the user's edits, and you used `mode: "merge"` so
      the `record` page stays.
- [ ] There are no `<…>` placeholders left, and none of the template's notes.
- [ ] In the MDX pages, each `<`, `</` and `{` outside a code block is inside backticks.
- [ ] `publish_document` returned no errors and no warnings.
