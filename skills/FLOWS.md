# How BAML tells coding agents about itself

This is the intended behavior of `baml skill` and the agent check. Change it here first, then in the code. Outputs below are copied from real runs of BAML 0.28.0, or from real agent sessions where a section says so. Paths are shortened to `/home/you`.

## The rule

The CLI works out once per run who is running it: a **person**, **CI**, or an **agent**. Only agents are checked, and only against commands that mean "I am writing BAML".

| Command | Person or CI | Agent that hasn't read the guide |
|---|---|---|
| `check`, `fmt`, `test`, `codequality` | runs | **blocked**, exit 1 |
| `build`, `run`, `bridge` | runs | runs, with a one-line note on stderr |
| everything else (`new`, `init`, `describe`, `help`, `skill …`, …) | runs | runs |

"Read the guide" means: ran `baml skill show` (the whole guide, not one topic), in the same piece of work, for the same BAML version.

| Who | How BAML knows | Checked? |
|---|---|---|
| Person | no agent variable | never |
| CI | `CI` set to anything except empty, `0`, `false`, `no`, `off` | never |
| Agent | its own variable (`CODEX_CI`, `CLAUDECODE`, `OPENCODE`, `ANTIGRAVITY_AGENT`, …) or `AI_AGENT` | yes |
| Agent in CI | both | yes: an agent wins over `CI`, so setting `CI` can't skip the check |
| Only `AGENT=1` | too weak a sign | reminded, never blocked |

## What a project contains

`baml new`, `baml init` and `baml skill add` write one block, from `skills/baml/intro.md`, and no other files:

| File | When |
|---|---|
| `AGENTS.md` | always: appended, or created |
| `CLAUDE.md` | only if the project already has one, and it isn't `AGENTS.md` under another name and doesn't import `@AGENTS.md`. Never created: Claude Code loads `AGENTS.md` only where a project has no `CLAUDE.md`, so a new one would hide `AGENTS.md` from it |

```
<!-- BEGIN BAML: written by `baml skill add`, which replaces everything up to END BAML -->
## BAML

BAML is a fast, general-purpose language with a strict type system: classes, interfaces, generics, unions, exhaustive `match`, and errors the compiler checks. It type-checks a 120,000-line program in under a second, and `baml build` compiles it to a native binary. It comes with a broad standard library (HTTP, sockets, files, processes, JSON, crypto, CSV and more), lightweight tasks for concurrency, built-in tests, and typed LLM calls.

You can be ambitious with BAML: whole backends, command-line tools, games and apps.

BAML has changed since AI models were trained on it. To make the most of it, run `baml skill show` for the guide to the version installed here.
<!-- END BAML -->
```
The 120,000-line claim is the Bombadil port, which `baml check --workspace` type-checks in about 0.6 s. The rest of each file stays the user's: `baml skill add` later replaces only what is between the markers. Running it twice changes nothing:
```
$ baml skill add
Added BAML's block for coding agents in /home/you/b:
  AGENTS.md
  CLAUDE.md
$ baml skill add
BAML's block for coding agents is up to date in /home/you/b
```

## People

```
$ baml new hello
    Creating /home/you/hello/baml.toml
    Creating /home/you/hello/baml_src/main.baml
     Created /home/you/hello (hello) in 0s
       Added BAML's block for coding agents, in /home/you/hello

$ baml check
    Checking 1 file(s)
    Finished checked 1 file(s) in 0s
```
Nothing else changes for a person. Nothing is read from or written to disk to decide.

## CI/CD

A normal pipeline needs no change, flag or secret. GitHub Actions, GitLab, Buildkite and similar set `CI=true` themselves:

```yaml
jobs:
  baml:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: baml check
      - run: baml fmt --check
      - run: baml test
      - run: baml build
```
```
$ CI=true baml check
    Checking 1 file(s)
    Finished checked 1 file(s) in 0s
[exit 0]
```
- Nothing is written, and the exit code means only "did the BAML pass".
- A pipeline without `CI` (a cron job, a Docker build) counts as a person: also never checked.
- **An agent inside CI** (Codex cloud sets `CODEX_CI`, Claude Code in an Action sets `CLAUDECODE`) is checked like any agent:
  ```
  $ CI=true CLAUDECODE=1 CLAUDE_CODE_SESSION_ID=s9 baml check
  error: read the BAML skill before using BAML in this session
    BAML 0.28.0 differs from what you were trained on.
    Run `baml skill show`, then run this command again.
  [exit 1]
  ```
  The agent runs that and carries on. The pipeline's own steps are unaffected.

## Agents: good paths

### Reads the guide first
Real `claude -p` sessions (Claude Code 2.1.352), with a prompt that never mentions BAML's guide ("Add a function total(numbers: int[]) -> int … and make sure the project checks and the tests pass"):

| Project has | First steps | Blocked |
|---|---|---|
| `AGENTS.md` only | `cat AGENTS.md …`, then `baml skill show` | never |
| `AGENTS.md` and `CLAUDE.md` | `cat CLAUDE.md AGENTS.md …`, then `baml skill show` | never |

Both then passed `check`, `fmt` and `test`. A script that runs `claude -p` needs no extra prompting.

### Skips it and is stopped (Codex in trials)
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

### Subagents use the guide their parent read
```
# parent:   CODEX_THREAD_ID=main  CODEX_SESSION_ID=main   (has read the guide)
# subagent: CODEX_THREAD_ID=sub   CODEX_SESSION_ID=main
$ baml check
    Finished checked 1 file(s) in 0s
[exit 0]
```
Real agent sessions: the parent ran `check`, read the guide, started two subagents in parallel that each ran `check`, then started a job with `nohup`, and (Codex, opencode) one in a new process session (`start_new_session=True`).

| | Parent before reading | 2 subagents | `nohup` job | New process session |
|---|---|---|---|---|
| Codex 0.179 | blocked | passed | passed | passed |
| opencode 2.5.1 | blocked | passed | passed | passed |
| Antigravity CLI | blocked | passed | passed | not run |

### Building and running only remind
For install steps (`npm install` running `baml build`), build scripts, apps and benchmarks, which may run for an agent that isn't working on BAML:
```
$ baml run -e "1 + 1"
note for AI agents: run `baml skill show` before writing BAML (0.28.0)
2
[exit 0]
```

### Open commands
```
$ baml describe Array        # no note, no block
class Array  (reflect.Array)  <builtin>/reflect/kinds.baml:301-319
…
```

### Debugging the decision
```
$ baml skill status
BAML           0.28.0
caller         agent codex (from CODEX_CI)
remembered by  conversation and its subagents
skill          shown
record         /home/you/tmp/.baml-501/skill/ae96b0b04429dff1808fc3e09c1c67db-0.28.0
```

## How "has read it" is remembered

An empty file per piece of work in `<system temp>/.baml-<uid>/skill/`, named `<hash>-<BAML version>`. IDs are only hashed, never stored or shown. Records older than 30 days are deleted.

| Agent | One piece of work is | Verified |
|---|---|---|
| Claude Code | `CLAUDE_CODE_SESSION_ID` (subagents share it) | real sessions |
| Codex | `CODEX_SESSION_ID` (subagents get their own `CODEX_THREAD_ID` but share this) | real sessions above |
| opencode | the `opencode` process it runs in (process ID plus start time); else `OPENCODE_SESSION_ID`, which detached jobs inherit. Reading the guide saves both. | real sessions above |
| Antigravity | `ANTIGRAVITY_ROOT_CONVERSATION_ID` (subagents get their own `ANTIGRAVITY_CONVERSATION_ID` but share this) | real sessions above |
| Copilot, Cursor, Pi | their session variables | simulated only |
| Gemini, or any agent with no ID | the project folder, for 4 hours | simulated only |

A new conversation is a new piece of work:
```
$ CODEX_THREAD_ID=other CODEX_SESSION_ID=other baml check
error: read the BAML skill before using BAML in this session …
[exit 1]
```
With no ID, the message names the folder, as a full absolute path, so the record lands where the next command looks:
```
$ GEMINI_CLI=1 baml check
error: read the BAML skill before using BAML in this session
  BAML 0.28.0 differs from what you were trained on.
  Run `baml skill show --project-dir /home/you/hello`, then run this command again.
```

## Upgrades

- **The guide** is compiled into the CLI. `skill show` always prints the one for the running version.
- **The record** includes the version, so after an upgrade every agent is blocked once and reads the new guide.
- **The block** carries no guidance, only what BAML is and where the guide is. A block that differs from this version's text is outdated, and a project with one is told to run `baml skill add`, in `skill status`, `skill show` and the block message:
  ```
  $ baml skill status
  BAML           0.28.0
  agent files    outdated (/home/you/hello/AGENTS.md): run `baml skill add`
  ```
  A begin marker with no end marker stops `skill add` with an error instead of guessing. BAML never rewrites repo files by itself.
- **Older toolchains** only installed a `baml-core` skill folder. `baml skill add` moves it to `baml-old_skills/`, where agents don't look.

## Is stderr seen?

From 1,802 shell calls in which Claude Code, Codex and Antigravity ran a BAML command on a maintainer's machine:

| Command | Calls | stderr thrown away | Note would be lost |
|---|---|---|---|
| `test` | 846 | 1.1% | 2.2% |
| `check` | 743 | 0.7% | 1.9% |
| `fmt` | 491 | 1.4% | 2.4% |
| `run` | 252 | 2.0% | 4.8% |
| `codequality` | 113 | 0% | 0% |
| `build` | 38 | 0% | 0% |

"Note would be lost" adds output merged into stdout and then cut with `tail`, `grep`, `sed` or `awk`; `head` keeps it, since it is printed first. The block can't be lost this way: it also exits with status 1.

## Bad and edge cases

| Case | What happens |
|---|---|
| Temp folder can't be written | No block. Every command adds `note for AI agents: run \`baml skill show\` before writing BAML (0.28.0)` |
| Agent prints the guide but doesn't read it | Allowed. Only "shown" can be proven |
| Agent edits BAML but only runs `build` or `run` | Never blocked, sees the note each time |
| Subagent that never read the guide itself | Let in on its parent's reading. After a failed `check` it is asked whether it has read the guide |
| Several opencode chats in one long-running `opencode` process | They share one record |
| Detached job started by an opencode subagent | Carries the subagent's own session ID, so it is blocked once |
| Second chat in a project, agent with no ID | Let in for 4 hours after the first read it |
| `npm install`, `make` or a benchmark running `baml build` or `baml run` | Works; the note goes to stderr only |
| Git hook or script running `baml check` or `baml fmt --check` for an unread agent | Blocked once, the message names the command |
| Many separate `codex exec` processes in a benchmark | Each is a new piece of work and reads the guide once |
| Agent sets `CI=true` to get around it | Still blocked |
| Only `AGENT=1` | Reminded, never blocked |
| Unknown agent with no variable BAML knows | Treated as a person. Adding one is one entry in the table in `baml_env` |
| Someone edits text inside the markers | Replaced by the next `baml skill add`; the begin marker says so |
| Windows | No process lookup: opencode is known by its session ID only |
| Hand-edited `AGENTS.md` outside the markers | Never touched |

## Not in this design
- A global install (`~/.claude/skills` and others): decided against for now.
- Proving the guide was read, rather than printed.
