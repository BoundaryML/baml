# BAML agent skill

`baml-cli` compiles these files in. Update them with the code that introduces
or removes the behavior they describe.

- `baml/SKILL.md` is what `baml skill add` writes into a project. It only
  points at `baml skill show`, so an installed copy never goes stale. Don't
  put guidance in it.
- `baml/AGENTS.md` is what it adds to the project's `AGENTS.md`.
- `baml/guide.md` is what `baml skill show` prints. Keep it under 18 KB: some
  agents cut off long command output, and every agent pays to read it.
- `baml/topics/<topic>.md` is what `baml skill show <topic>` prints. Keep each
  one under 25 KB. A new file needs an entry in `SkillTopic`.

The separate `BoundaryML/baml-skill` repository is legacy-only. Keep it
available for toolchains released before skills were embedded.
