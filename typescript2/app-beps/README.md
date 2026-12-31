# BEP & BCS Proposal Application (`app-beps`)

Web application powering [beps.boundaryml.com](https://beps.boundaryml.com) for managing **BAML Enhancement Proposals (BEPs)** and team-only **Boundary Cloud System (BCS)** design proposals. Built with **Next.js 15 (App Router)**, **Convex**, and **BAML** (`@boundaryml/baml-bridge`) for real-time collaboration, structured feedback tracking, AI analysis, and agent CLI workflows.

## Tech Stack

| Layer | Technology | Purpose |
| --- | --- | --- |
| **Framework** | Next.js 15 (App Router), React 19 | Pages, server actions, API routes |
| **Backend** | Convex | Real-time database, queries, mutations, HTTP & Node actions |
| **Language** | TypeScript 5 | End-to-end type safety |
| **Styling & UI** | Tailwind CSS 4, shadcn/ui (Radix primitives), Lucide React | Design system and components |
| **Editing & Rendering** | MDXEditor / Lexical, `react-markdown`, `unified`/`remark`/`rehype`, Shiki, Mermaid | Markdown authoring, syntax highlighting, diagrams, sandboxed BCS rendering |
| **AI & BAML** | Anthropic SDK (`claude-sonnet-4-20250514`), BAML v1 SDK (`baml_src/` -> `baml_sdk/`) | Streaming Q&A assistant and automated version-change feedback analysis |
| **Package Manager** | Bun | Dependency management and scripts |

---

## Features

### BEP Management
- **Versioned proposals** with full content and page snapshots on every edit (`bepVersions`), diff/history views, and per-version routes (`/beps/[number]/v/[version]`). New BEPs are always assigned the next sequential number automatically on the server.
- **Hierarchical multi-page BEPs** (`bepPages`) supporting nested sub-pages via `parentSlug`.
- **Lifecycle statuses**: `draft`, `proposed`, `pending`, `accepted`, `implemented`, `rejected`, `superseded`, plus shepherds, implementers (`implementedBy`), and `isGoodReference` markers.
- **Version-scoped comments** (`discussion`, `concern`, `question`) with block-level node anchors (`nodeId`, `nodeType`, `nodeText`), threaded replies, emoji reactions (`thumbsUp`, `thumbsDown`, `heart`, `thinking`), and resolution workflows.
- **Decisions, open issues, stances & presence**: record decisions and open issues linked back to source comments, capture per-version user stances (`support`, `neutral`, `oppose`), and show live viewer presence.
- **Slack notifications** (`convex/slack.ts`): posts and updates proposal threads in `#beps` when `SLACK_BOUNDARY_BOT_TOKEN` is configured, escaping user-supplied text and disabling link previews.
- **AI Assistant & Version Analysis**:
  - Streaming interactive Q&A and version comparison via `POST /api/ai/stream-assistant` (authenticated Next.js proxy forwarding to the Convex HTTP action with `X-Beps-Server-Secret`).
  - Background version-change feedback analysis (`convex/analysisJobsNode.ts`) invoking the BAML function `AnalyzeVersionChanges` defined in `baml_src/version_analysis.baml`.
- **Import / Export & `bep` CLI**: export a single BEP or all BEPs as agent-friendly ZIP bundles (the all-BEPs bundle includes an executable `bep` CLI script and `skills/bep.md`), and import edited markdown back as new versions.

### BCS Design Proposals (Team Only)
- **System design proposals for Boundary Cloud** at `/bcs`, with versions, title, status, shepherds, and implementers (`implementedBy`), viewable as a status board or sortable list searchable by number, title, author, or shepherd. Each proposal has a main page and optional nested sub-pages stored per version.
- **Markdown with illustrations or full HTML**: a page can be Markdown (GFM tables/lists, ` ```mermaid ` diagrams, passthrough raw HTML for inline SVGs or `<style>` blocks — avoid blank lines inside HTML blocks so Markdown does not terminate them) or a standalone HTML document. `src/lib/bcs-render.ts` renders Markdown on the server with Shiki highlighting and block IDs (`data-bcs-block`). Links to `pages/<slug>.md` (or `index.md`) open that page in the app.
- **Sandboxed rendering**: pages render inside `<iframe sandbox>` without `allow-same-origin` (and `/bcs/[number]/raw` serves a CSP `sandbox` header), preventing page scripts from accessing app cookies or navigating the parent window. A small script in rendered Markdown uses `postMessage` to navigate to sibling pages within the same proposal.
- **Team-only access & isolated storage**:
  - GitHub OAuth (`/api/auth/github`) requests `read:user user:email read:org`. The callback verifies active membership in the `BoundaryML` GitHub org and sets a signed, `HttpOnly` `bcs_session` cookie valid for 14 days (CLI tokens minted from it share the same expiration). If the org restricts OAuth apps, an org owner must approve the app under Organization Settings -> Third-party access.
  - The browser never queries BCS Convex tables directly. All `convex/bcs*.ts` functions require `BCS_CONVEX_SECRET`, passed only by Next.js server code, keeping BCS data isolated from BEP Slack notifications, exports, AI analysis, and public agent APIs.
- **Comments, stances, decisions & issues**:
  - Page-level or Markdown block-level (`data-bcs-block`) threaded comments with types (`discussion`, `concern`, `question`), reactions, edit/delete, and resolve/reopen (`convex/bcsComments.ts`). Keyboard users can select blocks via "pick a part" (Tab, Enter, Escape). HTML pages support page-level comments only.
  - Per-version stances (`convex/bcsStances.ts`), decisions (`/bcs/[number]/decisions`), and open issues (`/bcs/[number]/issues`, `convex/bcsTracking.ts`), linkable from comment threads.
  - `/bcs/[number]?comment=<id>` jumps directly to a comment's page (and historical version if a later version removed that page).
- **Slack integration** (`convex/bcsSlack.ts`): posts a per-proposal thread in `BCS_SLACK_CHANNEL` (must be a private channel with the `SLACK_BOUNDARY_BOT_TOKEN` bot invited), updating the root summary message and replying on new versions, status changes, comments, replies, resolutions, decisions, and issues. Disabled when `BCS_SLACK_CHANNEL` is unset.
- **`bep bcs` CLI**: supports `bep bcs pull` (into `BCS/BCS-001-<title>/`), `bep bcs new "Title" <file-or-dir>`, `bep bcs push <n>` (rejects stale base versions), `bep bcs comments <n>` (Markdown or `--json`, including current source for anchored blocks), and `bep bcs reply <n> <comment-id> "text"` (supports `--agent <id>`, `BCS_AGENT`, or auto-detection of `CLAUDECODE`; `--agent none` disables). Authenticates with `BCS_TOKEN` obtained at `/bcs/token` against `/api/agent/bcs`.

---

## Authentication & Write Security

- **Public reads, collaborator-only writes**: BEPs are public to read without signing in. Writing to BEPs, posting comments/decisions/issues/stances, using the AI assistant, and minting BEP API tokens require signing in with GitHub as an active `BoundaryML` organization member or an invited login in `BEPS_TOKEN_GUESTS`. Accounts are matched strictly by GitHub account ID (never by display name).
- **Server-guarded Convex functions**: Anyone can call a public Convex function directly because the deployment URL is in client JavaScript. Every public Convex mutation, action, HTTP action, and non-public query must start with `requireServerSecret(...)` (`convex/serverSecret.ts`). Public queries never return whole `users` documents, and API tokens live in a separate `apiTokens` table.
- **Browser mutation proxy**: Client components write via `useBepMutation` (`src/hooks/use-bep-mutation.ts`) -> `POST /api/beps/write`, which verifies the signed session cookie, injects the acting user's ID from the session (preventing spoofing), attaches `BCS_CONVEX_SECRET`, and dispatches mutations allowlisted in `src/lib/bep-writes.ts`.
- **CI guard check**: `bun run check:convex-guards` (`scripts/check-convex-guards.mjs`) statically verifies that every public Convex function checks `requireServerSecret` or is explicitly listed as publicly readable. Add new browser-callable BEP mutations to `src/lib/bep-writes.ts` and new public read-only queries to `PUBLIC_QUERIES` in `scripts/check-convex-guards.mjs`.

---

## Getting Started

### Prerequisites
- [Bun](https://bun.sh/) and [Node.js](https://nodejs.org/) 20+ (both required — the setup commands and `dev`/`build` scripts invoke `bun`/`bunx` directly, and `scripts/generate-baml.sh` invoked by `bun run dev` and `bun run baml:generate` calls `node` directly)
- A [Convex](https://convex.dev/) project
- [Infisical CLI](https://infisical.com/docs/cli/overview) if running `bun run dev` as configured (`dev:next` and `dev:convex` wrap commands with `infisical run --env=test -- ...`)
- An [Anthropic API key](https://console.anthropic.com/) (for AI assistant & version analysis)
- Note on BAML toolchain: `bun run baml:generate` runs `scripts/generate-baml.sh`, which automatically downloads the BAML wrapper matching `[toolchain].version` in `baml.toml` and generates the gitignored `baml_sdk/` directory. A locally installed `baml` binary is only required for `bun run baml:check`.

### Local Setup

1. **Navigate to the app directory and install dependencies**
   ```bash
   cd typescript2/app-beps
   bun install
   ```

2. **Configure environment variables**

   If not using Infisical, copy `.env.example.local` to `.env.local` and populate the variables below:
   ```bash
   cp .env.example.local .env.local
   ```

3. **Generate the BAML SDK and start development servers**
   ```bash
   # Uses Infisical (`--env=test`) for Next.js + Convex after generating baml_sdk/
   bun run dev
   ```
   To run without Infisical (using `.env.local` directly):
   ```bash
   bun run baml:generate
   bunx convex dev   # in terminal 1
   bunx next dev     # in terminal 2
   ```

4. Open [http://localhost:3000](http://localhost:3000).

### Environment Variables

#### Next.js / Vercel
| Variable | Required | Purpose |
| --- | --- | --- |
| `NEXT_PUBLIC_CONVEX_URL` | Yes | Convex deployment URL (e.g. `https://<deployment>.convex.cloud`) |
| `CONVEX_SITE_URL` | Required for local Convex backends (optional for cloud) | Override Convex HTTP actions URL (defaults to `NEXT_PUBLIC_CONVEX_URL` with `.convex.cloud` replaced by `.convex.site`). When running a local Convex backend, set this to the HTTP-action URL on the next port (e.g. `http://127.0.0.1:3211` when `NEXT_PUBLIC_CONVEX_URL` is `http://127.0.0.1:3210`) because the `.convex.cloud` -> `.convex.site` fallback leaves a local URL unchanged. |
| `GITHUB_CLIENT_ID` | Recommended | GitHub OAuth app client ID |
| `GITHUB_CLIENT_SECRET` | Recommended | GitHub OAuth app client secret |
| `BCS_SESSION_SECRET` | Yes (for sign-in & writes) | HMAC signing secret (>= 32 chars, trimmed) for `bcs_session`, `beps_user`, and `bcs_` CLI tokens |
| `BCS_CONVEX_SECRET` | Yes (for sign-in & writes) | Shared secret (>= 32 chars, trimmed) matching Convex's `BCS_CONVEX_SECRET` |
| `BEPS_TOKEN_GUESTS` | Optional | Comma-separated GitHub logins of non-org collaborators allowed to sign in, write to BEPs, and mint BEP API tokens |
| `BCS_DEV_VIEWER` | Dev only | GitHub login used to bypass the `bcs_session` cookie when `NODE_ENV !== "production"` |
| `BCS_DEV_GITHUB_ID` | Dev only | Numeric GitHub account ID paired with `BCS_DEV_VIEWER` (defaults to `"dev"`) for local `/profile` tokens |

#### Convex Deployment (Dashboard -> Settings -> Environment Variables)
| Variable | Required | Purpose |
| --- | --- | --- |
| `BCS_CONVEX_SECRET` | Yes | Must match the Next.js app's `BCS_CONVEX_SECRET` (>= 32 chars) |
| `ANTHROPIC_API_KEY` | For AI features | Used by `/api/ai/stream-assistant` and BAML `ClaudeSonnet` client in `analysisJobsNode.ts` |
| `SLACK_BOUNDARY_BOT_TOKEN` | Optional | Slack bot token for BEP (`#beps`) and BCS Slack threads |
| `BCS_SLACK_CHANNEL` | Optional | Private Slack channel ID for BCS proposal threads |

> **Note:** In a checkout where `npx convex dev` ran in anonymous mode, `npx convex env set ... --prod` updates the local backend rather than production — configure production Convex environment variables via the Convex dashboard. If a required BCS variable is missing, `/bcs` displays which setting is unset instead of throwing an unhandled error.

### GitHub OAuth, Local Development & Vercel Previews
Configure the GitHub OAuth app with:
- **Homepage URL**: `https://beps.boundaryml.com`
- **Authorization callback URL**: `https://beps.boundaryml.com/api/auth/github/callback`

The production callback sets host-only session cookies on `beps.boundaryml.com` before redirecting to `https://*.vercel.app`, `https://*-boundaryml.vercel.app`, or `http://localhost:<port>`, so redirected `localhost` and preview origins do **not** receive the session cookie and are **not** signed in. For local development sign-in (when `NODE_ENV !== "production"`), set `BCS_DEV_VIEWER=<your-github-login>` in `.env.local` (and also set `BCS_DEV_GITHUB_ID=<your-numeric-github-id>` if you need local `/profile` API tokens).

---

## Project Structure

```text
typescript2/app-beps/
├── baml.toml                               # Pinned BAML toolchain version & TS generator config
├── baml_src/                               # BAML schemas & prompts (generates ignored baml_sdk/)
│   ├── clients.baml                        # ClaudeSonnet client & StandardRetry policy
│   ├── types.baml                          # Version analysis data types
│   └── version_analysis.baml               # AnalyzeVersionChanges function
├── scripts/
│   ├── generate-baml.sh                    # Downloads pinned BAML wrapper & runs `baml generate`
│   ├── check-convex-guards.mjs             # Static check ensuring public Convex functions are guarded
│   └── check-convex-guards.test.mjs        # Unit tests for check-convex-guards
├── convex/                                 # Convex backend
│   ├── schema.ts                           # BEP & BCS database schema
│   ├── http.ts                             # HTTP router (/api/ai/stream-assistant, secret-guarded)
│   ├── beps.ts                             # BEP CRUD, pages, versioning, import
│   ├── comments.ts                         # BEP threaded comments, reactions, resolution
│   ├── decisions.ts                        # BEP decision tracking
│   ├── issues.ts                           # BEP open issues
│   ├── userStances.ts                      # Per-version user stances
│   ├── presence.ts                         # Live viewer presence
│   ├── export.ts                           # Single-BEP and all-BEPs export queries
│   ├── users.ts                            # Users, roles, GitHub sign-in, API tokens
│   ├── slack.ts                            # BEP Slack notifications (#beps)
│   ├── analysisJobs.ts                     # Version analysis job state & queries
│   ├── analysisJobsNode.ts                 # Node action invoking baml_sdk AnalyzeVersionChanges
│   ├── bcs.ts                              # Team-only BCS proposals & versions
│   ├── bcsComments.ts                      # BCS comments, replies, reactions
│   ├── bcsStances.ts                       # BCS per-version stances
│   ├── bcsTracking.ts                      # BCS decisions & open issues
│   ├── bcsSlack.ts                         # BCS private-channel Slack notifications
│   ├── bcsAgents.ts                        # Known agent metadata for BCS replies
│   ├── serverSecret.ts                     # BCS_CONVEX_SECRET verification helper
│   ├── migrations.ts                       # Data migrations
│   └── lib/prompts.ts                      # AI assistant prompt builder
├── src/
│   ├── app/
│   │   ├── page.tsx                        # Home (BEP board/list)
│   │   ├── login/page.tsx                  # GitHub OAuth sign-in
│   │   ├── profile/page.tsx                # User profile & BEP API token management
│   │   ├── users/page.tsx                  # User role management
│   │   ├── beps/
│   │   │   ├── new/page.tsx                # Create BEP
│   │   │   └── [number]/                   # View BEP, sub-pages, versions, comments, decisions, issues, AI
│   │   ├── bcs/                            # Team-only BCS list, reader, editor, comments, decisions, issues, token
│   │   └── api/
│   │       ├── agent/beps/                 # Agent BEP CRUD, pull ZIP, comments & replies
│   │       ├── agent/bcs/                  # Team-only BCS agent CRUD, comments & replies
│   │       ├── ai/stream-assistant/        # Collaborator-gated proxy to Convex AI streaming endpoint
│   │       ├── auth/github/                # GitHub OAuth initiate & callback
│   │       ├── beps/                       # Browser BEP write proxy, session check, user management list
│   │       ├── bcs/                        # BCS session check & logout
│   │       └── token/route.ts              # Server-gated BEP API token issuance
│   ├── components/                         # UI (shadcn/ui), providers, editor/mdx, bep, comments, decisions, issues, ai-assistant
│   ├── hooks/
│   │   ├── use-bep-mutation.ts             # Client hook posting BEP writes to /api/beps/write
│   │   └── use-theme.ts                    # Theme hook
│   └── lib/                                # Export/import utils, BEP/BCS auth & write allowlist, BCS render/outline, Shiki themes, static `bep` CLI & skill
├── docs/THEMING.md                         # Color tokens & dark mode guide
├── next.config.mjs
├── vercel.json                             # Vercel git deployment config (`main`)
└── .env.example.local
```

---

## Data Model

Defined in `convex/schema.ts`:

### BEP Tables
- **`users`**: `name`, `avatarUrl?`, `githubId?`, `role` (`"bdfl" | "team" | "unset" | "admin" | "shepherd" | "member"`), `boundaryEmail?`, `slackUserId?`, `isSpecialAccount?`, `createdAt`.
- **`apiTokens`**: `userId`, `token`, `createdAt` — stored separately from `users` so public queries never expose tokens.
- **`beps`**: `number`, `title`, `status` (`"draft" | "proposed" | "pending" | "accepted" | "implemented" | "rejected" | "superseded"`), `shepherds`, `implementedBy?`, `content?`, `supersededBy?`, `slackThreadTs?`, `isGoodReference?`, `createdAt`, `updatedAt`.
- **`bepVersions`**: `bepId`, `version`, `title`, `content?`, `pagesSnapshot?` (includes `parentSlug?`), `editedBy`, `editNote?`, `createdAt`.
- **`bepPages`**: `bepId`, `slug`, `title`, `content`, `order`, `parentSlug?`, `createdAt`, `updatedAt`.
- **`comments`**: `bepId`, `versionId?`, `pageId?`, `authorId`, `parentId?`, `type` (`"discussion" | "concern" | "question"`), `content`, `anchor?` (`{ nodeId, nodeType, nodeText }`), `reactions?`, `resolved`, `resolvedBy?`, `resolvedAt?`, `createdAt`, `updatedAt`.
- **`decisions`**: `bepId`, `title`, `description`, `rationale?`, `sourceCommentIds`, `participants`, `decidedAt`, `createdAt`.
- **`openIssues`**: `bepId`, `title`, `description?`, `raisedBy`, `assignedTo?`, `sourceCommentId?`, `relatedCommentIds?`, `resolved`, `resolution?`, `resolvedAt?`, `createdAt`.
- **`userStances`**: `bepId`, `versionId`, `userId`, `stance` (`"support" | "neutral" | "oppose"`), `comment?`, `createdAt`, `updatedAt`.
- **`presence`**: `bepId`, `userId`, `lastSeen`.
- **`versionAnalysisJobs`**: `bepId`, `versionId`, `previousVersionId`, `status` (`"pending" | "analyzing" | "completed" | "failed"`), structured `result?`, `error?`, timestamps.
- **`summaries`**: `bepId`, `commentIds`, `content`, `themes?`, `suggestedUpdates?`, `status` (`"draft" | "approved" | "applied"`), `model`, `promptVersion`, timestamps.

### BCS Tables (Server-Only via `BCS_CONVEX_SECRET`)
- **`bcsDocs`**: `number`, `title`, `status`, `authors`, `currentVersion`, `shepherds?`, `implementedBy?`, `openComments?`, `commenters?`, `openIssues?`, `slackThreadTs?`, timestamps.
- **`bcsDocVersions`**: `docId`, `version`, `note?`, `createdBy`, `pages?` (`slug`, `title`, `parentSlug?`, `format`), `changed?`, `createdAt`.
- **`bcsVersionPages`**: `docId`, `version`, `slug?`, `format?` (`"markdown" | "html"`), `content?`, `html?`.
- **`bcsComments`**: `docId`, `page`, `version`, `anchor?` (`{ block, text }`), `parentId?`, `author`, `agent?`, `body`, `type?`, `reactions?`, `editedAt?`, `deleted?`, `resolved`, `resolvedBy?`, `resolvedAt?`, `createdAt`.
- **`bcsDecisions`**, **`bcsIssues`**, **`bcsStances`**: BCS equivalents of decisions, open issues, and per-version stances keyed by `docId` and GitHub login strings.

---

## HTTP & Agent API Reference

### BEP Agent Endpoints (Next.js)
| Endpoint | Method | Auth | Description |
| --- | --- | --- | --- |
| `/api/agent/beps` | `GET` | Public | List all BEPs (always returns JSON), or fuzzy-match a BEP via `?name=` (`query`/`q`) with optional `omitOtherVersions=true` and `format=markdown\|json` (`format=markdown` applies to searches only; list mode returns JSON). |
| `/api/agent/beps` | `POST` | Bearer `bep_...` | Create a new BEP (`{ title, content, pages?: [{ slug, title, content, parentSlug? }], shepherds? }`). |
| `/api/agent/beps` | `PUT` | Bearer `bep_...` | Update an existing BEP (`{ number, title?, content?, pages?, editNote?, versionMode?: "new" \| "current" }`). Omitting `pages` keeps existing pages. Providing `pages` replaces the full page set: existing pages whose `slug` is not in the array are deleted, and `pages: []` deletes all pages. With `versionMode: "current"`, the current version's page snapshot is overwritten. |
| `/api/agent/beps/pull` | `GET` | Public | Download `all-beps-YYYY-MM-DD.zip` containing `Claude.md`, `NEW-BEP/INSTRUCTIONS.md`, `skills/bep.md`, executable `bep` CLI script, and per-BEP folders (`meta.json`, `README.md`, `pages/...`). |
| `/api/agent/beps/[number]/comments` | `GET` | Public | Fetch current-version comment threads with anchor context (`?format=json\|markdown`, `?includeResolved=true`). |
| `/api/agent/beps/[number]/comments/reply` | `POST` | Bearer `bep_...` | Reply to an existing BEP comment (`{ commentId, content, type?: "discussion" \| "concern" \| "question" }`). |

API tokens (`bep_...`) are managed at `/profile` via `/api/token` and are available to BoundaryML org members and logins listed in `BEPS_TOKEN_GUESTS`.

### BCS Agent Endpoints (Team Only)
All routes require `Authorization: Bearer bcs_...` (minted at `/bcs/token`):
| Endpoint | Method | Description |
| --- | --- | --- |
| `/api/agent/bcs` | `GET`, `POST` | List BCS proposals or create a new proposal (`{ title, pages, status? }` or legacy `{ title, html, status? }`). |
| `/api/agent/bcs/[number]` | `GET`, `PUT` | Fetch a BCS proposal with all pages or push a new version (`{ baseVersion?, pages?, html?, note?, title?, status? }`). `pages` is the complete page set: pages omitted from it are removed from the new version. `html` replaces only the main page. |
| `/api/agent/bcs/[number]/comments` | `GET` | Fetch BCS comment threads (`?format=json\|markdown`, `?includeResolved=true`), including current block source for Markdown anchors. |
| `/api/agent/bcs/[number]/comments/reply` | `POST` | Reply to a BCS comment thread (`{ commentId, body, agent? }`). |

### App, Auth & AI Endpoints (Next.js)
- `POST /api/ai/stream-assistant`: streams plain-text Claude responses for BEP Q&A and version comparison (`{ bepId, fromVersionId?, toVersionId?, question, quickAction?, conversationHistory? }`). Requires collaborator sign-in; forwards with `X-Beps-Server-Secret` to the Convex HTTP action of the same path.
- `POST /api/beps/write`: executes an allowlisted Convex BEP mutation (`src/lib/bep-writes.ts`) as the signed-in collaborator.
- `GET /api/beps/session`: returns the signed-in collaborator or `null`.
- `GET /api/beps/users`: lists users with emails and roles for `/users` (team & BDFL only).
- `GET /api/auth/github` & `GET /api/auth/github/callback`: GitHub OAuth flow.
- `GET /api/token` & `POST /api/token`: fetch or regenerate the authenticated user's BEP API token.
- `GET /api/bcs/session` & `POST /api/bcs/logout`: inspect team session status and clear `bcs_session` + `beps_user` cookies.

---

## Single-BEP Export & Import Format

Exporting a single BEP (`src/lib/export-utils.ts`) generates a ZIP with:

```text
BEP-001/
├── README.md                 # Frontmatter + current content + current-version comments
├── AGENT_CONTEXT.md          # Agent-oriented summary and file guide
├── metadata.json             # Structured BEP metadata
├── pages/
│   ├── background.md         # Additional pages (nested folders when parentSlug is set)
│   └── background/
│       └── research.md
├── discussion/
│   ├── issues.md             # Open and resolved issues
│   └── decisions.md          # Recorded decisions
└── history/
    ├── versions.md           # Version index
    ├── v1/v1_readme.md       # Per-version snapshots & comments
    └── summaries.md          # AI-generated summaries (when present)
```

Comments embedded in exported Markdown appear under `<!-- block-comments -->` and `<!-- comments -->` delimiters:

```markdown
<!-- block-comments -->

<!-- @discussion by AuthorName | "anchored block text..." -->
> Comment content
<!-- /@discussion -->

<!-- /block-comments -->
```

Importing edited Markdown files strips embedded comment sections and creates a new BEP version with clean content.

---

## Development & Deployment

### Available Scripts (`package.json`)
```bash
bun run dev                 # Generate baml_sdk/ and run Next.js + Convex in parallel (via Infisical --env=test)
bun run dev:next            # Run only Next.js dev server (via Infisical --env=test)
bun run dev:convex          # Run only Convex dev server (via Infisical --env=test)
bun run build               # Generate baml_sdk/ and run `next build`
bun run start               # Start production Next.js server
bun run lint                # Run ESLint
bun run baml:check          # Validate baml_src/ with local `baml` CLI
bun run baml:generate       # Download pinned BAML wrapper and regenerate gitignored baml_sdk/
bun run check:convex-guards # Verify all public Convex functions check requireServerSecret or are explicitly public
```

### Theming & Code Blocks
- Semantic color tokens and dark mode live in `src/app/globals.css`. See [docs/THEMING.md](docs/THEMING.md) for guidelines.
- In `ShikiCodeBlock` (`src/components/ui/shiki-code-block.tsx`), unlabeled fenced code blocks and `baml` fences default to TypeScript highlighting. Use `text` or `plaintext` fences for ASCII/Unicode diagrams to preserve alignment.
- Add shadcn/ui primitives to `src/components/ui/` with:
  ```bash
  bunx --bun shadcn@latest add <component-name>
  ```

### Database Migrations
Add one-off migrations to `convex/migrations.ts` and invoke them against the target Convex deployment.

### Deployment
1. **Convex**: deploy functions with `bunx convex deploy` and set Convex production environment variables (`BCS_CONVEX_SECRET`, `ANTHROPIC_API_KEY`, and optional Slack variables) in the Convex dashboard.
2. **Vercel**: `vercel.json` enables automatic deployments for `main`. Configure Next.js environment variables (`NEXT_PUBLIC_CONVEX_URL`, GitHub OAuth credentials, `BCS_SESSION_SECRET`, `BCS_CONVEX_SECRET`, and optional `BEPS_TOKEN_GUESTS`) in Vercel project settings. Keep `BCS_CONVEX_SECRET` identical across Vercel and Convex.
