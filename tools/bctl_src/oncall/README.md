# bctl oncall

`bctl oncall` manages the release on-call roster and weekly handoff notifications. The source of truth is [`data/schedule.oncall`](./data/schedule.oncall), which holds both metadata (Slack config and rotation rosters) and week-by-week shift assignments.

Invoke via `bctl oncall ...` (with `tools/` on `PATH` via `.envrc`) or `./tools/bctl oncall ...`.

## Updating `schedule.oncall`

- **Swap shifts**: edit [`data/schedule.oncall`](./data/schedule.oncall) ([open in github.dev](https://github.dev/BoundaryML/baml/blob/canary/tools/bctl_src/oncall/data/schedule.oncall)) and open a PR. PRs that only modify `tools/bctl_src/oncall/data/schedule.oncall` are validated by CI and automatically enqueued into the merge queue.
- **Add or remove someone from the roster**: update `roster_by_rotation` in `data/schedule.oncall`, then run `bctl oncall check --fix` to regenerate `roster_by_human` and canonical formatting. Member names map to Slack emails as `<name>@boundaryml.com`.

## `schedule.oncall` file format

The file has three parts:

- **Metadata**: YAML inside `#` comments between `# BEGIN_ONCALL_METADATA` and `# END_ONCALL_METADATA`, containing `slack_config` (`notification_channel`), `roster_by_rotation`, and `roster_by_human` (derived from `roster_by_rotation`).
- **Schedule lines**: `YYYY-MM-DD <rotation>=<person> ...`, in chronological order with pairs matching `roster_by_rotation` order.
- **Comments**: lines starting with `#`.

## CLI commands

- `bctl oncall current` — prints the current `oncall-releases` assignee from `data/schedule.oncall` using today's Pacific (`America/Los_Angeles`) date.
- `bctl oncall check [--fix]` — parses and validates `data/schedule.oncall`. With `--fix`, rewrites the file in canonical form (syncing `roster_by_human`, pair order, and formatting).
- `bctl oncall notify [--post-to-slack]` — previews the weekly handoff message (upcoming oncaller, previous oncaller, next 3 upcoming shifts, and release/changelog/contributor-thanks steps) and two reminders scheduled for the next 9:00 AM and 12:00 PM Pacific. With `--post-to-slack` (requires `SLACK_BOUNDARY_BOT_TOKEN`), posts to `slack_config.notification_channel` (currently `#general`) and schedules the reminders in the handoff thread.
- `bctl oncall fill-schedule` — when less than 1 month of shifts remains, appends weekly round-robin shifts out to a 4-month horizon and rewrites `data/schedule.oncall` in canonical form.
- `bctl oncall notify-failure --jobs <jobs> --run-url <url> [--channel <channel>] [--dry-run]` — posts a workflow failure alert mentioning the current `oncall-releases` assignee to Slack (defaulting to `slack_config.notification_channel`; requires `SLACK_BOUNDARY_BOT_TOKEN` unless `--dry-run` is set).

## Automation

Configured in [`.github/workflows/oncall.yml`](../../../.github/workflows/oncall.yml):

- **Pull requests** touching `tools/bctl`, `tools/bctl_src/**`, or `.github/workflows/oncall.yml`: runs `bctl oncall check` and auto-enqueues schedule-only PRs into the merge queue.
- **Weekly schedule (Thursdays 4:00 PM Pacific, DST-aware)** and manual `workflow_dispatch`:
  - `notify`: validates the schedule and runs `bctl oncall notify --post-to-slack`.
  - `fill-schedule`: runs `bctl oncall fill-schedule` and opens a PR on `oncall/fill-schedule` if new weeks were appended.
- **Failure alerts**: if any job fails, `notify-failure` alerts Slack via `bctl oncall notify-failure`.
