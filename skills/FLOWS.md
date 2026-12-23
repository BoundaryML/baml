# How BAML treats people, CI and coding agents

This is the intended behavior. Change it here first, then in the code. Every output is from a real run of BAML 0.28.0, with paths shortened to `/home/you`.

## Why

BAML has changed since AI models were trained on it, and an agent that writes it from memory writes code that doesn't compile. So agents must read the guide for the installed version before they write BAML. Nobody else should notice any of this.

1. People and CI are never checked.
2. An agent prints the guide with `baml skill show` before commands that mean "I am writing BAML". Other commands only remind it, or say nothing.
3. A conversation and its subagents read the guide once per BAML version.
4. A project gets one short block in `AGENTS.md`, and in `CLAUDE.md` if there is one, that tells agents what BAML is and where the guide is.
5. Nothing about this can leave anyone stuck. When BAML can't remember a reading, the agent gets a reminder instead of a block.

## 1. People and CI are never checked

```
$ baml check
    Checking 1 file(s)
    Finished checked 1 file(s) in 0s
```

Nothing is read from or written to disk to decide. A pipeline needs no change, flag or secret: CI systems set `CI=true` themselves, and a pipeline without it (a cron job, a Docker build) counts as a person.

An agent running inside CI is still an agent: Codex cloud sets `CODEX_CI`, Claude Code in an Action sets `CLAUDECODE`. Setting `CI` doesn't skip the check.

## 2. Agents read the guide for this version first

| Command | Agent that hasn't read the guide |
|---|---|
| `check`, `fmt`, `test`, `codequality` | blocked, exit 1 |
| `build`, `run`, `bridge` | runs, with a note on stderr |
| everything else (`new`, `init`, `describe`, `skill …`, …) | runs |

An agent that skips the guide:

```
$ baml check
error: read the BAML skill before using BAML in this session
  BAML 0.28.0 differs from what you were trained on.
  Run `baml skill show`, then run this command again.
[exit 1]

$ baml skill show            # prints the 16.8 KB guide for this version
$ baml check
    Finished checked 1 file(s) in 0s
[exit 0]
```

Printing one topic (`baml skill show rust`) doesn't count. The reading is saved only once the guide has reached stdout.

`build`, `run` and `bridge` only remind, because install steps, build scripts and benchmarks run them for agents that aren't working on BAML:

```
$ baml run -e "1 + 1"
note for AI agents: run `baml skill show` before writing BAML (0.28.0)
2
```

Real `claude -p` sessions (Claude Code 2.1.352), asked only to add a function and a test, read `AGENTS.md`, ran `baml skill show` before writing any BAML, and were never blocked, with and without a `CLAUDE.md`.

## 3. A conversation reads it once, subagents included

Real sessions: the parent ran `check`, read the guide, started two subagents in parallel that each ran `check`, then started a job with `nohup`.

| | Parent before reading | 2 subagents | `nohup` job |
|---|---|---|---|
| Codex 0.179 | blocked | passed | passed |
| opencode 2.5.1 | blocked | passed | passed |
| Antigravity CLI | blocked | passed | passed |

A new conversation, or a new BAML version, reads the guide again.

## 4. Projects get a block in `AGENTS.md`

```
$ baml new hello
    Creating /home/you/hello/baml.toml
    Creating /home/you/hello/baml_src/main.baml
     Created /home/you/hello (hello) in 0s
       Added BAML's block for coding agents, in /home/you/hello
```

`AGENTS.md` gets the text of `skills/baml/intro.md`:

```
<!-- BEGIN BAML: written by `baml skill add`, which replaces everything up to END BAML -->
## BAML

BAML is a fast, general-purpose language with a strict type system: …

You can be ambitious with BAML: whole backends, command-line tools, games and apps.

BAML has changed since AI models were trained on it. To make the most of it, run `baml skill show` for the guide to the version installed here.
<!-- END BAML -->
```

- `baml new`, `baml init` and `baml skill add` write it. Running `skill add` again replaces only the text between the markers. The rest of the file is never touched.
- `CLAUDE.md` gets the block too when the project has one, unless it is `AGENTS.md` under another name or imports `@AGENTS.md`. It is never created: Claude Code loads `AGENTS.md` only where a project has no `CLAUDE.md`.
- The block holds no guidance, so it never goes stale. A block from another version is reported by `baml skill status`, `baml skill show` and the block message, and `baml skill add` updates it.
- Older toolchains installed a `baml-core` skill folder. `baml skill add` moves it to `baml-old_skills/`, where agents don't look.
- Nothing outside the project is changed: an `AGENTS.md` that links outside it is skipped with a note.

## 5. Nobody gets stuck

| Case | What happens |
|---|---|
| The temp folder can't be written, or other users can change it | no block; every command adds the note |
| Only `AGENT=1` is set | reminded, never blocked |
| An agent BAML doesn't know | treated as a person |
| `npm install`, `make` or a benchmark runs `baml build` or `baml run` | works; the note goes to stderr |
| A git hook runs `baml check` for an agent that hasn't read the guide | blocked once; the message names the command |
| A begin marker without an end marker | `skill add` stops with an error instead of guessing |

## Notes

- **Who is running it.** An agent is known by its own variable (`CLAUDECODE`, `CODEX_CI`, `OPENCODE`, `ANTIGRAVITY_AGENT`, …) or `AI_AGENT`. Adding an agent is one entry in the table in `baml_env::caller`.
- **How a reading is remembered.** An empty file in `<system temp>/.baml-<uid>/skill/`, named by a hash of the agent's ID and the BAML version. IDs are never stored or shown. Records are deleted after 30 days. `baml skill status` shows the decision and the record.

  | Agent | One conversation is |
  |---|---|
  | Claude Code | `CLAUDE_CODE_SESSION_ID` |
  | Codex | `CODEX_SESSION_ID` (each subagent has its own `CODEX_THREAD_ID`) |
  | opencode | the `opencode` process (ID and start time), else `OPENCODE_SESSION_ID` |
  | Antigravity | `ANTIGRAVITY_ROOT_CONVERSATION_ID` |
  | Copilot, Cursor, Pi | their session variables (not tried with real sessions) |
  | Gemini, or no ID | the project folder, for 4 hours; the message names it with `--project-dir` |

- **Is the stderr note seen?** In 1,802 shell calls where Claude Code, Codex and Antigravity ran BAML on a maintainer's machine, the note would have been lost in 0–4.8% of calls, depending on the command. A block can't be lost: it exits with status 1.
- **What isn't proven.** Only that the guide was printed, not that it was read.
- **Not in this design.** A global install (`~/.claude/skills` and others).
