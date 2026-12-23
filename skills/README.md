# BAML agent skill

[FLOWS.md](FLOWS.md) is how BAML should treat people, CI and coding agents. Change it first when that changes.

`baml-cli` compiles these files in. Update them with the code that introduces
or removes the behavior they describe.

- `baml/intro.md` is what every agent is told first. `baml skill add` writes
  it as a marked block in the project's `AGENTS.md`, and in `CLAUDE.md` if
  there is one, and replaces only that block when the text changes. It only points at `baml skill show`, so
  an installed copy never goes stale. Don't put guidance in it, and keep every
  claim in it true: it is the first thing an agent reads about BAML.
- `baml/guide.md` is what `baml skill show` prints. Keep it under 18 KB: some
  agents cut off long command output, and every agent pays to read it.
- `baml/topics/<topic>.md` is what `baml skill show <topic>` prints. Keep each
  one under 25 KB. A new file needs an entry in `SkillTopic`.

The separate `BoundaryML/baml-skill` repository is legacy-only. Keep it
available for toolchains released before skills were embedded.
