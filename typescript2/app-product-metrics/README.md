# Product metrics

Serves the live Product Metrics dashboard on Fly (`boundary-product-metrics`), runs daily raw-data sync and weekly metric aggregation jobs into PlanetScale Postgres, and supports weekly `#general` Slack reports via GitHub Actions.

## Architecture overview

- **Dashboard (`GET /`)**: Queries the four most recent rows from `plg_weekly_metrics` directly on each request (no in-process cache) and renders four grouped bar charts with Plotly (`Total Discord users`, `Distinct GitHub issue authors`, `Sheep Council`, and `Early Access Program`) above two embedded PostHog dashboards (`PLG CLI Metrics` and `PLG Website Metrics`).
- **Daily background jobs (Fly)**: The Fly app runs as one always-on machine (`min_machines_running = 1`) for its two daily in-process cron schedules in `America/Los_Angeles` (5:00 AM external data sync and 6:00 AM weekly aggregation). It does not run Chromium or schedule Slack posts.
- **Weekly `#general` Slack report (GitHub Actions)**: Dispatched every Friday at 8:00 AM `America/Los_Angeles` by the [`Product metrics Slack report`](../../.github/workflows/product-metrics-slack-report.yml) workflow, which launches Playwright Chromium to screenshot `GET /` and uploads the composed PNG with a Block Kit summary to Slack.

## Local development

From `typescript2/`, install dependencies and start the server with runtime secrets from Infisical:

```bash
pnpm install
SLACK_CHANNEL_ID=C07UTQN7N1X infisical run --env=prod-product-metrics -- pnpm --filter app-product-metrics dev
```

The dashboard is served at `http://localhost:3000` and the health check at `GET /healthz`.

Generate the Prisma client (ignored by Git) before running tests and typechecking from `typescript2/`:

```bash
pnpm --filter app-product-metrics prisma:generate
pnpm --filter app-product-metrics test
pnpm --filter app-product-metrics typecheck
```

## Infisical environments

The repository's `.infisical.json` selects the `boundary-tools` project, so commands in this README specify only `--env=...`:

- `prod-product-metrics`: Runtime secrets for the backend (Slack, PostHog, Discord, Luma, Zoom, and runtime PlanetScale Postgres credentials). The existing Infisical-to-Fly secrets sync publishes these secrets to `boundary-product-metrics`.
- `prod-humans`: Administrative secrets for humans and agents, including DDL-only PlanetScale Postgres credentials (`POSTGRES_OPSBOT_DDL_USERNAME` and `POSTGRES_OPSBOT_DDL_PASSWORD`) required for schema migrations. These are not synced to Fly.

## Database

Prisma connects to PlanetScale Postgres using `POSTGRES_OPSBOT_HOST`, `POSTGRES_OPSBOT_PORT`, `POSTGRES_OPSBOT_DATABASE`, `POSTGRES_OPSBOT_USERNAME`, and `POSTGRES_OPSBOT_PASSWORD`. `src/database-url.ts` assembles the connection URL at runtime and always appends `sslmode=verify-full` (not configurable via Infisical).

Run read-only Prisma commands with `prod-product-metrics`, and override the runtime credentials with the DDL credentials from `prod-humans` when deploying migrations:

```bash
infisical run --env=prod-product-metrics -- pnpm --filter app-product-metrics prisma:validate
infisical run --env=prod-product-metrics -- infisical run --env=prod-humans -- sh -c 'export POSTGRES_OPSBOT_USERNAME="$POSTGRES_OPSBOT_DDL_USERNAME" POSTGRES_OPSBOT_PASSWORD="$POSTGRES_OPSBOT_DDL_PASSWORD"; pnpm --filter app-product-metrics prisma:migrate:deploy'
```

The Prisma schema (`prisma/schema.prisma`) defines two tables:

- `plg_weekly_metrics`: One mutable aggregate row per week keyed by `week_start_date` (Monday 00:00 in `America/Los_Angeles`), with `recorded_at` recording the collection timestamp. `total_discord_user_count` and `sheep_council_discord_user_count` are nullable because Discord does not provide historical membership snapshots; `sheep_council_zoom_attendance_count` and `sheep_council_active_count` are also nullable.
- `plg_weekly_metrics_raw`: Raw source payloads keyed by `(week_start_date, recorded_at, rawMetricType)` where `rawMetricType` is `SHEEP_COUNCIL_MEETINGS` or `EAP_MEETINGS`. Payloads contain participant personal data and must remain access-controlled; password-bearing Luma Zoom join URLs and OAuth credentials are not persisted.

## Scheduled jobs and HTTP endpoints

### Daily external data sync (5:00 AM PT)

Every day at 5:00 AM in `America/Los_Angeles` (`DAILY_EXTERNAL_DATA_SYNC_CRON = '0 5 * * *'`), the server runs two independent raw-data jobs for the current Monday-to-Monday week and inserts one `SHEEP_COUNCIL_MEETINGS` row and one `EAP_MEETINGS` row into `plg_weekly_metrics_raw` sharing the same `recorded_at`:

- `src/jobs/fetch-sheep-council-zoom.ts`: Discovers occurrences of the recurring Zoom meeting (`ZOOM_SHEEP_COUNCIL_MEETING_ID`) within the week and captures both Zoom `past` and `report` participant pages.
- `src/jobs/fetch-luma-eap.ts`: Discovers Zoom-based Luma events whose name exactly matches `LUMA_EVENT_NAME`, captures their approved guest pages, resolves each event's numeric Zoom meeting ID to the closest occurrence within 24 hours, and captures both `past` and `report` Zoom participant pages when available. Upcoming or unavailable occurrences are stored with `resolution: "not-found"` and retried on subsequent daily runs.

Trigger a single external sync job on demand with `POST /sync-external-data` (unauthenticated; requires `Content-Type: application/json`, exact keys `raw_metric_type` and `raw_metric_period`, and a seven-day Monday-to-Monday range; concurrent identical requests are deduplicated in-process). Use `"eap-meetings"` or `"sheep-council-meetings"` for `raw_metric_type`:

```bash
curl --fail-with-body --request POST --header 'Content-Type: application/json' \
  --data '{"raw_metric_type":"sheep-council-meetings","raw_metric_period":{"start":"2026-08-24","end":"2026-08-31"}}' \
  https://boundary-product-metrics.fly.dev/sync-external-data
```

### Daily snapshot and weekly aggregation (6:00 AM PT)

Every day at 6:00 AM in `America/Los_Angeles` (`DAILY_SNAPSHOT_CRON = '0 6 * * *'`), the server runs `snapshot()`, which calls `aggregateWeeklyMetric` (`src/jobs/aggregate-weekly-metric.ts`) for the current Monday-to-Monday week and upserts `plg_weekly_metrics` by `week_start_date`:

- Reads the latest `SHEEP_COUNCIL_MEETINGS` and `EAP_MEETINGS` rows from `plg_weekly_metrics_raw` for the selected week.
- Counts external Zoom attendees (`internal_user === false`) whose combined duration for one occurrence is at least 600 seconds (10 minutes) for both Sheep Council and EAP meetings.
- Counts distinct approved Luma guests per event from the EAP raw capture.
- Queries distinct GitHub issue authors from PostHog's `github_boundaryml_baml__issues` warehouse table.
- Fetches current exact total and Sheep Council role Discord member counts from the bot-authenticated guild member list.
- Upserts into `plg_weekly_metrics` only after all source operations and payload validations succeed; `sheep_council_active_count` remains `null`.

Trigger aggregation for the current week (`POST /snapshot`) or a specific Monday-to-Monday week (`POST /aggregate-weekly-metric`) using `SLACK_POST_TRIGGER_TOKEN`:

```bash
infisical run --env=prod-product-metrics -- sh -c \
  'curl --fail-with-body --request POST --header "Authorization: Bearer $SLACK_POST_TRIGGER_TOKEN" https://boundary-product-metrics.fly.dev/snapshot'

infisical run --env=prod-product-metrics -- sh -c \
  'curl --fail-with-body --request POST --header "Authorization: Bearer $SLACK_POST_TRIGGER_TOKEN" --header "Content-Type: application/json" --data '\''{"start":"2026-08-17","end":"2026-08-24"}'\'' https://boundary-product-metrics.fly.dev/aggregate-weekly-metric'
```

### Manual CLI Slack summary (`POST /post`)

Trigger the on-demand text-and-chart CLI summary to `SLACK_CHANNEL_ID`:

```bash
infisical run --env=prod-product-metrics -- sh -c \
  'curl --fail-with-body --request POST --header "Authorization: Bearer $SLACK_POST_TRIGGER_TOKEN" https://boundary-product-metrics.fly.dev/post'
```

## Weekly Slack report (GitHub Actions)

The Friday `#general` notification is sent by the [`Product metrics Slack report`](../../.github/workflows/product-metrics-slack-report.yml) GitHub Actions workflow every Friday at 8:00 AM `America/Los_Angeles`.

The workflow installs Playwright's matching Chromium build and runs `pnpm --filter app-product-metrics report:slack` (`src/scripts/send-slack-report.ts` -> `src/jobs/send-slack-report.ts`) against `https://boundary-product-metrics.fly.dev/`:

- Waits for the four native Plotly charts to render and for embedded PostHog `[data-attr="insight-card"]` elements to become visible, non-loading, error-free, and stable for 20 seconds (independent of panel titles, so PostHog panels can be renamed, added, removed, or reordered without modifying this job).
- Awaits `document.fonts.ready`, captures each embedded PostHog dashboard at its full scrollable size, and composites the native and embedded screenshots without clipping or overlapping.
- Retries failed captures up to three times with a fresh browser and exponential backoff (5s initial delay).
- Resolves a public channel name via `conversations.list` (or uses a Slack channel ID directly) and uploads the PNG plus Block Kit message using `SLACK_BOUNDARY_BOT_TOKEN` from the protected `boundary-tools-prod` GitHub environment.
- Uploads the captured PNG as a workflow artifact (`product-metrics-dashboard`, 7-day retention).

To dispatch manually (defaults to `#general`; use a channel ID such as `C07UTQN7N1X` for private channels where the bot is already a member):

```bash
gh workflow run product-metrics-slack-report.yml -f channel=C07UTQN7N1X
```

## Deploy

Run from `typescript2/` so the Docker build context includes the workspace lockfile. Runtime secrets are managed independently by the Infisical-to-Fly sync.

```bash
flyctl deploy . --config app-product-metrics/fly.toml --remote-only
flyctl scale count 1 --app boundary-product-metrics --yes
```

### Configuration and API permissions

- **Non-secret config**: Schedules (`DAILY_EXTERNAL_DATA_SYNC_CRON`, `DAILY_SNAPSHOT_CRON`), timezone (`WEEKLY_POST_TIMEZONE`), Slack channel (`SLACK_CHANNEL_ID`), Discord invite/guild name (`DISCORD_INVITE_CODE`, `DISCORD_GUILD_NAME`), Luma event name (`LUMA_EVENT_NAME`), and Sheep Council Zoom meeting ID (`ZOOM_SHEEP_COUNCIL_MEETING_ID`) live in `fly.toml` or `.github/workflows/product-metrics-slack-report.yml`.
- **Slack**: Bot requires `channels:read`, `chat:write`, and `files:write`. Delivery resolves public channel names via `conversations.list`, then uploads images via `files.getUploadURLExternal`, the returned upload URL, and `files.completeUploadExternal` (not webhooks or the retired `files.upload`). The GitHub workflow reads `SLACK_BOUNDARY_BOT_TOKEN` from the protected `boundary-tools-prod` environment.
- **PostHog**: Personal API key requires Query Read permission.
- **Discord**: Bot must be installed in the guild with **Server Members Intent** enabled to paginate guild members for exact total and Sheep Council role counts. The public invite code is used to validate the expected guild name/ID (and supplies the approximate member count for `POST /post`). Discord OAuth client ID and secret remain in Infisical and are unused at runtime.
- **Luma**: API key must belong to the Boundary calendar.
- **Zoom**: Server-to-Server OAuth app must have permission to read past meeting instances, report participants, and past-meeting participants.

## Manual `POST /post` metric definitions

These definitions apply specifically to the manual `POST /post` summary (`src/report.ts`), whose inputs are cached in-process for 15 minutes (separate from the live `GET /` dashboard and Friday screenshot workflow):

- Covers the four most recently completed Monday-to-Monday weeks in `America/Los_Angeles`; each retention calculation uses the preceding week (five weeks of cohort membership total).
- CLI activity queries `cli_invocation` events with `environment = 'production'` and `robot = 0` via eight concurrent PostHog HogQL queries (one summary and one release query per week), preserving chronological order.
- Existing users appear in both the reporting week and prior week; new users appear only in the reporting week; retention is `existing / prior`.
- Each reporting-week user is attributed to the `major.minor` release from their latest CLI invocation in the week (or `unknown` if missing/malformed).
- Discord metrics are point-in-time: approximate guild member count from the public invite and exact Sheep Council role count from the bot guild-members API.
- BAML Early Access online join rate is approved Luma guests with a non-null `joined_at` divided by approved guests across matching Zoom events in the reporting week (measures Luma join-link usage rather than Zoom duration; registering for two sessions counts once per session).
- Panic and segfault counts are reported as unavailable because the CLI emits invocation-start telemetry without completion or crash events.
