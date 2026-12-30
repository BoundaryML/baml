# Compiler tour

An interactive guide to how BAML source becomes a running program: lexing and
parsing, HIR and types, MIR and its optimiser, the MIR linker, the Cranelift
native backend, the runtime (collector and scheduler), and the WebAssembly
backend. It is written for a reader who knows TypeScript and distributed
systems and has not built a compiler.

## Run it

    node tools/compiler-tour/server.mjs      # from baml_language/
    open http://127.0.0.1:4173

There is no build step and there are no dependencies beyond Node 20+.

Written answers and the "ask about this page" box call the Claude Code CLI in
print mode (`claude -p`), so they use the account the CLI is signed in to.
Ticking "verify against the code" lets the grader read the repository with
Read, Grep, and Glob only. Without the server (for example when the files are
opened from a static host) everything else still works and written answers can
be compared with a model answer.

| Variable      | Default            | Meaning                                  |
| ------------- | ------------------ | ---------------------------------------- |
| `PORT`        | `4173`             | port to listen on                        |
| `TOUR_MODEL`  | `sonnet`           | model alias passed to `claude --model`   |
| `TOUR_REPO`   | this checkout      | repository the deep check may read       |
| `TOUR_CLAUDE` | `claude`           | path to the CLI                          |

## Layout

    index.html, styles.css   shell and theme (Geist, light and dark)
    js/app.js                routing, progress, quizzes, grading UI
    js/widgets.js            interactive diagrams
    js/h.js                  helpers for writing pages
    content/part*.js         the pages, grouped by module
    content/data.js          data for the scripted widgets
    server.mjs               static server and the two grading endpoints

To add a page, add an object to a module's `pages` array in `content/`. A page
has an `id`, `title`, `lede`, `html`, and a `quizzes` map; `quiz("id")` and
`widget("name", {...})` place them in the text.

## Accuracy

Facts about the compiler were checked against the code at the commit this was
written on. The wasm backend module describes work on a separate branch and
says so on each page.
