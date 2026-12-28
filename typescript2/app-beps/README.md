# BEP Feedback Application

A standalone web application for managing BAML Enhancement Proposals (BEPs) and their feedback lifecycle. Built with **Next.js 15** and **Convex** for real-time collaboration, it provides a centralized platform for proposal discussion, AI-assisted analysis, and knowledge consolidation.

## Table of Contents

- [Features](#features)
- [Architecture](#architecture)
- [Tech Stack](#tech-stack)
- [Getting Started](#getting-started)
- [Project Structure](#project-structure)
- [Data Model](#data-model)
- [Key Concepts](#key-concepts)
- [API Reference](#api-reference)
- [Export/Import](#exportimport)
- [AI Integration](#ai-integration)
- [Development](#development)

---

## Features

### BEP Management
- **Create and edit proposals** with versioning support
- **Multi-page BEPs** - each proposal can have additional wiki-like pages
- **Status tracking** - Draft → Proposed → Accepted → Implemented/Rejected/Superseded
- **Full version history** - every change creates a new version with diff viewing
- **Real-time updates** - all changes sync instantly via Convex subscriptions

### Commenting System
- **Threaded comments** - hierarchical discussions with parent-child relationships
- **Inline comments** - select text to create location-specific comments anchored to specific passages
- **Comment types** - Discussion, Concern (blocking), Question
- **Reactions** - emoji reactions (thumbs up/down, heart, thinking)
- **Resolution workflow** - mark comments as resolved/unresolved
- **Version-scoped** - comments are tied to specific BEP versions

### Decision & Issue Tracking
- **Record decisions** - capture key decisions with rationale and source comments
- **Track open issues** - manage action items with assignment and resolution
- **Cross-version navigation** - click linked comments to navigate to their version

### AI Assistant
- **Interactive Q&A** - ask questions about BEP content
- **Version comparison** - analyze what changed between versions
- **Quick actions** - summarize changes, list addressed concerns
- **Streaming responses** - real-time AI responses using Claude

### Import/Export
- **Export as ZIP** - download BEP with all content, comments, decisions, issues
- **Agent-friendly format** - inline comments embedded in markdown for AI readability
- **Import markdown** - upload edited files to create new versions

---

### BCS Design Proposals (team only)
- **System design proposals for Boundary Cloud** at `/bcs`, with versions, a title and a status. The list is a board by status, like the BEP one, or a list filtered by status and sorted by update, both searchable by number, title, author or shepherd. A proposal's header changes its status and shows its shepherds and, once implemented, who implemented it (GitHub logins, set under Edit); its sidebar has a table of contents for the open page. A proposal has a main page and optional sub-pages in a tree, like BEP pages; each version holds all of them
- **Markdown with illustrations**: a page is Markdown (GitHub tables and lists, ```mermaid diagrams) where raw HTML passes through, so illustrations (inline SVG, a `<style>` block) can sit between paragraphs; or a whole HTML page. `src/lib/bcs-render.ts` renders Markdown on the server, and either way the page shows in the sandboxed frame, so its styles and the site's never mix. Inside an HTML block, leave no blank lines: Markdown ends the block there. Links to `pages/<slug>.md` (or `index.md`) open that page on the site
- **Team only**: the GitHub login callback decides who may read them and sets a signed, HttpOnly `bcs_session` cookie; every BCS page, action and route checks it on the server. The team is the active members of the BoundaryML organization on GitHub: sign-in asks for the `read:org` scope and the callback checks the membership with the viewer's token. GitHub only answers with that token, so membership is checked at sign-in; the cookie, and every CLI token made from it, expire 14 days after that check. If the organization restricts OAuth apps, an owner approves the BEPs app under the organization's Settings, Third-party access
- **The browser never reads the BCS tables**: `convex/bcs.ts` functions require `BCS_CONVEX_SECRET`, which only the server passes, and they live apart from `beps`, so the BEP Slack messages, export, AI analysis and the agent pull API never see them
- **Comments**: threads on a page, or on one block of a Markdown page (hover a paragraph, list item or diagram and click "+ Comment"), with replies, resolving and reopening (`convex/bcsComments.ts`). Blocks get a `data-bcs-block` id from their text, so a comment finds its block in later versions while that text is unchanged, and says so when it changed. A thread is a discussion, a concern (blocking) or a question, as on BEPs; any comment takes 👍 👎 ❤️ 🤔 reactions, and its author can edit or delete it (a deleted first comment with replies stays as "deleted"). `/bcs/<n>/comments` lists every thread across pages, filtered by state and kind. Members take a stance on each version (support, neutral or oppose, with an optional reason) from the header. Decisions (`/bcs/<n>/decisions`: what was decided and why) and open issues (`/bcs/<n>/issues`: raised, assigned, resolved with a resolution) work as on BEPs, and either can start from a comment thread ("Record decision", "Open issue"); both post in the proposal's Slack thread, and the board shows open issues. HTML pages take page comments only; from the keyboard, "pick a part" in the comments panel makes blocks focusable (Tab, Enter, Escape). A reply to a resolved thread reopens it. `/bcs/<n>?comment=<id>` opens a thread on whichever page it is, at the version it was started on if a later one removed that page
- **Slack**: each proposal gets a thread in `BCS_SLACK_CHANNEL` (`convex/bcsSlack.ts`). Its first message shows the title, status, authors, version and open comments and is edited as they change; new versions (with their note and changed pages), status changes, comments, replies and resolved threads are replies, mentioning the member when their Slack account is linked. The channel must be private, with the bot behind `SLACK_BOUNDARY_BOT_TOKEN` invited. Nothing is posted while `BCS_SLACK_CHANNEL` is unset
- **Pages are sandboxed**: shown in an `<iframe sandbox>` without `allow-same-origin` (and "Open full page" serves a CSP `sandbox`), so a page's scripts cannot read the site, its cookies or navigate it. A small script in rendered Markdown asks the site, by `postMessage`, to open another page of the same proposal; the site ignores any other request
- **`bep bcs`**: the `bep` script pulls (`bep bcs pull`, into `BCS/BCS-001-<title>/` as `index.md` or `index.html` plus `pages/<slug>.md`, nested pages in a folder named after their parent), creates (`bep bcs new "Title" page.md`, or a folder laid out the same way), pushes new versions of every page (`bep bcs push <n>`, refused when the server moved on since the pull), reads comment threads as BEP agents do (`bep bcs comments <n>`, Markdown or `--json`: each open thread with its replies, and for a thread on a block of a Markdown page that block's source in the current version) and replies to them (`bep bcs reply <n> <id> "text"`, posted to Slack like any reply; with `--agent claude`, or `BCS_AGENT`, or inside Claude Code, which sets `CLAUDECODE` (`--agent none` turns it off), the reply says it was written by the member's agent, and the site shows the agent's picture beside the member's and Slack names it) with `BCS_TOKEN`, a token a member gets at `/bcs/token` that expires with their sign-in, signed like the cookie and only good for the CLI routes (`/api/agent/bcs`). BCS proposals never come down in "export all"
- **Setup**: `BCS_SESSION_SECRET` (signs the cookie) and `BCS_CONVEX_SECRET` on the Next.js app (Vercel, Production), and the same `BCS_CONVEX_SECRET` on the Convex production deployment (dashboard, Settings, Environment Variables), each at least 32 characters; surrounding whitespace is ignored. For Slack, `BCS_SLACK_CHANNEL` on Convex: the channel's ID, from its details in Slack. A member sees which setting is missing at `/bcs` rather than an error. In a checkout where `npx convex dev` ran in anonymous mode, `npx convex env set ... --prod` changes the local backend, not production, so use the dashboard. In development, `BCS_DEV_VIEWER=<github login>` stands in for the cookie, since GitHub's login returns to the production site; add `BCS_DEV_GITHUB_ID=<numeric GitHub account ID>` to get an API token at `/profile` for the local user with that ID

## Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              BROWSER                                         │
│  ┌─────────────────────────────────────────────────────────────────────┐    │
│  │                     Next.js 15 App (App Router)                      │    │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────────────┐    │    │
│  │  │ BEP List │  │ BEP View │  │ Comments │  │ AI Assistant     │    │    │
│  │  │          │  │          │  │ (live)   │  │ (streaming)      │    │    │
│  │  └──────────┘  └──────────┘  └──────────┘  └──────────────────┘    │    │
│  │                                                                     │    │
│  │         Real-time subscriptions via Convex React hooks              │    │
│  └─────────────────────────────────────────────────────────────────────┘    │
└─────────────────────────────────────────────────────────────────────────────┘
                                      │
                          WebSocket (automatic)
                                      │
                                      ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                           CONVEX BACKEND                                     │
│  ┌─────────────────────────────────────────────────────────────────────┐    │
│  │                        Queries (real-time reads)                     │    │
│  │  ┌──────────────┐  ┌──────────────┐  ┌──────────────────────────┐  │    │
│  │  │ beps.list    │  │ comments.    │  │ decisions.byBep          │  │    │
│  │  │ beps.get     │  │   byBep      │  │ issues.byBep             │  │    │
│  │  └──────────────┘  └──────────────┘  └──────────────────────────┘  │    │
│  └─────────────────────────────────────────────────────────────────────┘    │
│  ┌─────────────────────────────────────────────────────────────────────┐    │
│  │                       Mutations (writes)                             │    │
│  │  ┌──────────────┐  ┌──────────────┐  ┌──────────────────────────┐  │    │
│  │  │ beps.create  │  │ comments.add │  │ decisions.create         │  │    │
│  │  │ beps.update  │  │ comments.    │  │ issues.create            │  │    │
│  │  │              │  │   resolve    │  │ issues.resolve           │  │    │
│  │  └──────────────┘  └──────────────┘  └──────────────────────────┘  │    │
│  └─────────────────────────────────────────────────────────────────────┘    │
│  ┌─────────────────────────────────────────────────────────────────────┐    │
│  │                        HTTP Actions (AI)                             │    │
│  │  ┌──────────────────────────────────────────────────────────────┐  │    │
│  │  │ /api/ai/stream-assistant - Streaming AI responses             │  │    │
│  │  └──────────────────────────────────────────────────────────────┘  │    │
│  └─────────────────────────────────────────────────────────────────────┘    │
└─────────────────────────────────────────────────────────────────────────────┘
                                      │
                                      ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                         CONVEX DATABASE                                      │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌───────────┐    │
│  │ users    │  │ beps     │  │ comments │  │ decisions│  │ summaries │    │
│  └──────────┘  └──────────┘  └──────────┘  └──────────┘  └───────────┘    │
│  ┌──────────┐  ┌──────────┐  ┌──────────────────────────────────────────┐  │
│  │ bepPages │  │openIssues│  │ bepVersions (content history)           │  │
│  └──────────┘  └──────────┘  └──────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## Tech Stack

| Layer               | Technology                      | Purpose                                  |
| ------------------- | ------------------------------- | ---------------------------------------- |
| **Framework**       | Next.js 15 (App Router)         | Server components, streaming             |
| **Backend**         | Convex                          | Real-time database, serverless functions |
| **Language**        | TypeScript 5                    | Type safety                              |
| **Styling**         | Tailwind CSS 4                  | Utility-first styling                    |
| **UI Components**   | shadcn/ui (Radix primitives)    | Accessible, customizable components      |
| **Icons**           | Lucide React                    | Icon library                             |
| **Markdown**        | react-markdown + remark-gfm     | GitHub-flavored markdown rendering       |
| **AI**              | Anthropic SDK (Claude Sonnet 4) | AI-assisted analysis                     |
| **Package Manager** | Bun                             | Fast installs, native TypeScript         |

---

## Getting Started

### Prerequisites

- [Bun](https://bun.sh/) (recommended) or Node.js 18+
- [BAML](https://boundaryml.com/quickstart) toolchain
- A [Convex](https://convex.dev/) account
- An [Anthropic API key](https://console.anthropic.com/) (for AI features)

### Installation

1. **Clone the repository**
   ```bash
   git clone <repository-url>
   cd beps-app
   ```

2. **Install dependencies**
   ```bash
   bun install
   ```

3. **Set up Convex**
   ```bash
   bunx convex dev --once
   ```
   This creates the `convex/` folder and links to your Convex project.

4. **Configure environment variables**

   Copy `.env.local.example` to `.env.local` and fill in the values:
   ```bash
   cp .env.local.example .env.local
   ```

   Required variables:
   ```env
   # Convex (populated automatically by `convex dev`)
   CONVEX_DEPLOYMENT=your-deployment-name
   NEXT_PUBLIC_CONVEX_URL=https://your-deployment.convex.cloud

   # Anthropic API (for AI features)
   ANTHROPIC_API_KEY=sk-ant-...

   # GitHub OAuth (recommended)
   GITHUB_CLIENT_ID=your-github-client-id
   GITHUB_CLIENT_SECRET=your-github-client-secret

   # Required for sign-in and every write, 32+ characters each. Set the same BCS_CONVEX_SECRET on
   # the Convex deployment too: npx convex env set BCS_CONVEX_SECRET ...
   BCS_SESSION_SECRET=...
   BCS_CONVEX_SECRET=...

   # GitHub logins outside the BoundaryML organization who may write to BEPs, comma-separated
   BEPS_TOKEN_GUESTS=

   # Local development: sign in as this GitHub login, since GitHub returns to the production site
   BCS_DEV_VIEWER=your-github-login
   BCS_DEV_GITHUB_ID=your-numeric-github-id
   ```

   **Setting up GitHub OAuth:**
   1. Go to [GitHub Developer Settings](https://github.com/settings/developers)
   2. Click "New OAuth App"
   3. Fill in the details:
      - Application name: `BEP Feedback` (or your preferred name)
      - Homepage URL: `https://beps.boundaryml.com`
      - Authorization callback URL: `https://beps.boundaryml.com/api/auth/github/callback`
   4. Copy the Client ID and generate a Client Secret
   5. Add them to your environment variables (Convex dashboard or hosting provider)

   **Vercel Preview Deployments:**
   GitHub OAuth works automatically with Vercel preview deployments. The OAuth flow
   routes through the production callback URL, then redirects back to the preview
   deployment with the authenticated user data. Allowed preview URL patterns:
   - `*.vercel.app`
   - `*-boundaryml.vercel.app`
   - `localhost:*` (for local development)

5. **Start the development server**
   ```bash
   bun run dev
   ```

   This runs both Next.js and Convex dev servers in parallel.

6. **Open the app**

   Navigate to [http://localhost:3000](http://localhost:3000)

### First-time Setup

1. Visit the app - you'll be prompted to enter your name
2. Your name-based identity is stored locally and synced with Convex
3. Start creating BEPs!

---

## Project Structure

```
beps-app/
├── convex/                           # Backend (Convex functions)
│   ├── schema.ts                     # Database schema definition
│   ├── users.ts                      # User queries/mutations
│   ├── beps.ts                       # BEP CRUD + versioning
│   ├── comments.ts                   # Comment operations
│   ├── decisions.ts                  # Decision tracking
│   ├── issues.ts                     # Issue management
│   ├── export.ts                     # Export query
│   ├── http.ts                       # HTTP endpoints (AI streaming)
│   ├── migrations.ts                 # Data migrations
│   └── lib/
│       └── prompts.ts                # AI prompt templates
│
├── src/
│   ├── app/                          # Next.js App Router pages
│   │   ├── layout.tsx                # Root layout with providers
│   │   ├── page.tsx                  # Home (BEP list)
│   │   ├── login/page.tsx            # Login page
│   │   ├── api/agent/beps/route.ts   # Public read-only BEP context API
│   │   └── beps/
│   │       ├── new/page.tsx          # Create BEP
│   │       └── [number]/
│   │           ├── page.tsx          # View BEP
│   │           └── edit/page.tsx     # Edit BEP
│   │
│   ├── components/
│   │   ├── ui/                       # shadcn/ui components
│   │   ├── providers/                # Context providers
│   │   ├── bep/                      # BEP-specific components
│   │   ├── comments/                 # Comment system
│   │   ├── decisions/                # Decision tracking
│   │   ├── issues/                   # Issue management
│   │   └── ai-assistant/             # AI assistant panel
│   │
│   ├── hooks/
│   │   └── use-text-selection.ts     # Text selection for inline comments
│   │
│   └── lib/
│       ├── utils.ts                  # Utility functions
│       ├── markdown.tsx              # Markdown styling
│       ├── export-utils.ts           # ZIP export formatting
│       └── import-utils.ts           # ZIP import parsing
│
├── package.json
├── tsconfig.json
├── next.config.ts
├── components.json                   # shadcn/ui config
└── .env.local.example
```

---

## Data Model

### Core Tables

#### Users
Simple name-based authentication for lightweight collaboration.

| Field       | Type                              | Description        |
| ----------- | --------------------------------- | ------------------ |
| `name`      | string                            | Display name       |
| `avatarUrl` | string?                           | Optional avatar    |
| `role`      | "admin" \| "shepherd" \| "member" | User role          |
| `createdAt` | number                            | Creation timestamp |

#### BEPs (Enhancement Proposals)
The core entity representing a proposal.

| Field       | Type                                                                               | Description                |
| ----------- | ---------------------------------------------------------------------------------- | -------------------------- |
| `number`    | number                                                                             | BEP number (e.g., 1, 2, 3) |
| `title`     | string                                                                             | Proposal title             |
| `status`    | "draft" \| "proposed" \| "accepted" \| "implemented" \| "rejected" \| "superseded" | Current status             |
| `content`   | string                                                                             | Main markdown content      |
| `shepherds` | Id<"users">[]                                                                      | Assigned shepherds         |
| `createdAt` | number                                                                             | Creation timestamp         |
| `updatedAt` | number                                                                             | Last update timestamp      |

#### BEP Versions
Tracks content history - every edit creates a new version.

| Field           | Type           | Description                 |
| --------------- | -------------- | --------------------------- |
| `bepId`         | Id<"beps">     | Parent BEP                  |
| `version`       | number         | Version number (1, 2, 3...) |
| `title`         | string         | Title at this version       |
| `content`       | string         | Content snapshot            |
| `pagesSnapshot` | PageSnapshot[] | All pages at this version   |
| `editedBy`      | Id<"users">    | Who made this edit          |
| `editNote`      | string?        | Optional change description |
| `createdAt`     | number         | When version was created    |

#### BEP Pages
Additional wiki-like pages within a BEP.

| Field     | Type       | Description      |
| --------- | ---------- | ---------------- |
| `bepId`   | Id<"beps"> | Parent BEP       |
| `slug`    | string     | URL-friendly ID  |
| `title`   | string     | Page title       |
| `content` | string     | Markdown content |
| `order`   | number     | Sort order       |

#### Comments
Threaded discussions with inline commenting support.

| Field       | Type                                    | Description                |
| ----------- | --------------------------------------- | -------------------------- |
| `bepId`     | Id<"beps">                              | Parent BEP                 |
| `versionId` | Id<"bepVersions">                       | Version this comment is on |
| `pageId`    | Id<"bepPages">?                         | Page (null = main content) |
| `authorId`  | Id<"users">                             | Comment author             |
| `parentId`  | Id<"comments">?                         | Parent for threading       |
| `type`      | "discussion" \| "concern" \| "question" | Comment type               |
| `content`   | string                                  | Markdown content           |
| `anchor`    | Anchor?                                 | Inline comment position    |
| `reactions` | Reactions?                              | Emoji reactions            |
| `resolved`  | boolean                                 | Resolution status          |

**Anchor structure** (for inline comments):
```typescript
{
  selectedText: string;   // The exact text commented on
  lineNumber: number;     // Line number in content
  lineContent: string;    // Full line content for matching
}
```

#### Decisions
Records of key decisions made during discussion.

| Field              | Type             | Description          |
| ------------------ | ---------------- | -------------------- |
| `bepId`            | Id<"beps">       | Parent BEP           |
| `title`            | string           | Decision title       |
| `description`      | string           | What was decided     |
| `rationale`        | string?          | Why this was decided |
| `sourceCommentIds` | Id<"comments">[] | Source comments      |
| `participants`     | Id<"users">[]    | People involved      |
| `decidedAt`        | number           | When decided         |

#### Open Issues
Action items and problems to be resolved.

| Field               | Type              | Description         |
| ------------------- | ----------------- | ------------------- |
| `bepId`             | Id<"beps">        | Parent BEP          |
| `title`             | string            | Issue title         |
| `description`       | string?           | Details             |
| `raisedBy`          | Id<"users">       | Who raised it       |
| `assignedTo`        | Id<"users">?      | Assignee            |
| `relatedCommentIds` | Id<"comments">[]? | Related comments    |
| `resolved`          | boolean           | Resolution status   |
| `resolution`        | string?           | How it was resolved |

---

## Key Concepts

### Version-Scoped Comments

Comments are tied to specific BEP versions. When viewing a historical version:
- You see only comments from that version
- The comment form is disabled (read-only mode)
- A banner indicates you're viewing history

This ensures feedback is always in context and prevents orphaned comments when content changes.

### Inline Comments

Select any text in the BEP content to attach a comment directly to that passage:

1. Select text in the content area
2. Click the floating "Add Comment" button
3. Choose comment type and write your feedback
4. The comment appears as a marker in the right margin

Inline comments are anchored by:
- The selected text
- Line number
- Line content (for matching)

### Real-time Collaboration

All data updates are live via Convex WebSocket subscriptions:
- Open a BEP in two browser windows
- Add a comment in one - it appears instantly in the other
- No refresh needed

### Issues vs Decisions

- **Issues**: Open problems that need resolution (action items)
- **Decisions**: Recorded outcomes from discussions (historical record)

Both can be created from comments to maintain traceability.

---

## API Reference

### Convex Queries

| Query                               | Description                        |
| ----------------------------------- | ---------------------------------- |
| `beps.list(status?, limit?)`        | List BEPs with optional filtering  |
| `beps.getByNumber(number)`          | Get BEP with all related data      |
| `beps.getNextNumber()`              | Get next available BEP number      |
| `comments.byBep(bepId)`             | All comments for a BEP             |
| `comments.byBepPage(...)`           | Comments for specific page/version |
| `decisions.byBep(bepId)`            | All decisions for a BEP            |
| `issues.byBep(bepId)`               | All issues for a BEP               |
| `export.getFullBepForExport(bepId)` | Complete BEP data for export       |

### Convex Mutations

Anyone can call a public Convex function directly, since the deployment's URL is in the site's JavaScript. So every public mutation takes `secret` and calls `requireServerSecret` first. The browser writes with `useBepMutation` (`src/hooks/use-bep-mutation.ts`) through `/api/beps/write`, which checks the signed cookie, fills in who is acting and adds the secret; list a new mutation in `src/lib/bep-writes.ts`. Writers are members of the BoundaryML GitHub organization and the logins in `BEPS_TOKEN_GUESTS`. BEPs themselves are public to read: never return whole `users` documents from a public query.

| Mutation                  | Description                      |
| ------------------------- | -------------------------------- |
| `beps.create(...)`        | Create new BEP                   |
| `beps.update(...)`        | Update BEP (creates new version) |
| `beps.updateStatus(...)`  | Change BEP status                |
| `beps.importVersion(...)` | Import content as new version    |
| `comments.create(...)`    | Add comment                      |
| `comments.resolve(...)`   | Mark comment resolved            |
| `decisions.create(...)`   | Record decision                  |
| `issues.create(...)`      | Create issue                     |
| `issues.resolve(...)`     | Resolve issue                    |

### HTTP Endpoints

| Endpoint                   | Method   | Description                                   |
| -------------------------- | -------- | --------------------------------------------- |
| `/api/ai/stream-assistant` | POST     | Stream AI responses for Q&A (requires sign-in) |
| `/api/agent/beps`          | GET      | Public read-only BEP listing/fetch for agents |
| `/api/agent/beps`          | POST     | Create a new BEP (requires API token)         |
| `/api/agent/beps`          | PUT      | Update an existing BEP (requires API token)   |
| `/api/agent/beps/pull`     | GET      | Download all BEPs as ZIP archive              |

### Public Agent Endpoint

`GET /api/agent/beps`

- Without query params: lists all BEPs.
- With `name=<bep-name-or-id>` (also accepts `query` or `q`): fuzzy-matches and returns a BEP bundle.
- Defaults to including all versions/history.
- Add `omitOtherVersions=true` to omit historical versions from the returned bundle.
- Add `format=markdown` to get raw markdown output instead of JSON.

#### Query Parameters

| Param | Type | Required | Description |
| --- | --- | --- | --- |
| `name` | string | No | Fuzzy BEP matcher (preferred key). |
| `query` | string | No | Alias for `name`. |
| `q` | string | No | Alias for `name`. |
| `omitOtherVersions` | boolean-ish | No | Truthy values (`1`, `true`, `yes`, `y`, `on`) omit `history/*` files. |
| `format` | string | No | `json` (default) or `markdown`. |

#### Success Responses

`200` list mode (`GET /api/agent/beps` with no query):

```json
{
  "mode": "list",
  "total": 2,
  "beps": [
    {
      "id": "BEP-001",
      "number": 1,
      "title": "Structured Error Payloads",
      "status": "accepted",
      "updatedAt": "2026-02-18T20:13:34.000Z"
    }
  ],
  "usage": {
    "list": "/api/agent/beps",
    "fetch": "/api/agent/beps?name=<bep-name-or-id>",
    "omitOtherVersions": "/api/agent/beps?name=<bep-name-or-id>&omitOtherVersions=true"
  }
}
```

`200` matched BEP JSON mode (`GET /api/agent/beps?name=<...>`):

```json
{
  "mode": "bep",
  "query": "structured error payloads",
  "matched": {
    "id": "BEP-001",
    "number": 1,
    "title": "Structured Error Payloads",
    "status": "accepted",
    "score": 1.732
  },
  "currentVersion": 5,
  "omitOtherVersions": false,
  "markdown": "<!-- FILE: README.md -->\n# BEP-001 ...",
  "files": [
    {
      "path": "README.md",
      "content": "# BEP-001 ..."
    }
  ]
}
```

Schema for `mode: "bep"` JSON responses:

| Field | Type | Notes |
| --- | --- | --- |
| `mode` | string | Always `"bep"` in this response shape. |
| `query` | string | Normalized user query used for fuzzy matching. |
| `matched` | object | Matched BEP metadata: `id`, `number`, `title`, `status`, `score`. |
| `currentVersion` | number | Current BEP version number. |
| `omitOtherVersions` | boolean | Echoes resolved filter flag from query params. |
| `markdown` | string | Flattened markdown bundle content (all selected `.md` files). |
| `files` | array | Per-file markdown entries: `{ path, content }`. |

`200` matched BEP markdown mode (`GET /api/agent/beps?name=<...>&format=markdown`):

```markdown
<!-- FILE: README.md -->
# BEP-001 Structured Error Payloads
...
```

#### Error Responses

`404` (no fuzzy match found):

```json
{
  "error": "Could not find a BEP that matches \"<query>\".",
  "suggestions": [
    { "id": "BEP-003", "title": "..." },
    { "id": "BEP-010", "title": "..." }
  ]
}
```

`500` (server misconfiguration, missing Convex URL):

```json
{
  "error": "Missing NEXT_PUBLIC_CONVEX_URL environment variable."
}
```

`502` (upstream Convex failure, or unrecognized export payload shape):

```json
{
  "error": "Failed to fetch BEP list.",
  "detail": "<error message>"
}
```

```json
{
  "error": "Failed to fetch BEP export data.",
  "detail": "<error message>"
}
```

```json
{
  "error": "Invalid BEP export payload shape."
}
```

#### CORS / Preflight

- `OPTIONS /api/agent/beps` is supported for browser preflight and returns `204`.
- CORS headers: `Access-Control-Allow-Origin: *`, `Access-Control-Allow-Methods: GET, POST, PUT, OPTIONS`, `Access-Control-Allow-Headers: Content-Type, Authorization`.

You should install the `beps` skill through our [skills](https://github.com/BoundaryML/skills) repository.

### Create BEP Endpoint

`POST /api/agent/beps`

Create a new BEP with optional additional pages (addenda).

#### Authentication

Requires a Bearer token in the `Authorization` header:
```
Authorization: Bearer bep_xxxxxxxxxxxxx
```

Get your API token from your profile page (`/profile`). Tokens are for BoundaryML organization members and for collaborators outside the organization listed in `BEPS_TOKEN_GUESTS` (GitHub logins, comma-separated, on the Next.js app): the page asks the server (`/api/token`), which checks the GitHub sign-in, and tokens are stored apart from user records (`apiTokens`), so no public query returns them.

#### Request Body

```json
{
  "title": "Your Proposal Title",
  "content": "# Your Proposal Title\n\n## Summary\n\n...",
  "pages": [
    {
      "slug": "background",
      "title": "Background Research",
      "content": "# Background\n\nDetailed research..."
    },
    {
      "slug": "examples",
      "title": "Code Examples",
      "content": "# Examples\n\nUsage examples..."
    }
  ]
}
```

| Field | Required | Description |
|-------|----------|-------------|
| `title` | Yes | The BEP title |
| `content` | Yes | Full markdown content |
| `pages` | No | Array of additional pages (addenda) |

**Page object:**

| Field | Required | Description |
|-------|----------|-------------|
| `slug` | Yes | URL-safe identifier (e.g., `"background"`, `"examples"`) |
| `title` | Yes | Display title for the page |
| `content` | Yes | Full markdown content |

#### Success Response

```json
{
  "success": true,
  "bepId": "abc123...",
  "number": 15,
  "formattedId": "BEP-015",
  "createdBy": "Your Name",
  "url": "https://beps.boundaryml.com/beps/15"
}
```

### Update BEP Endpoint

`PUT /api/agent/beps`

Update an existing BEP with optional page management.

#### Request Body

```json
{
  "number": 15,
  "content": "# Updated Content\n\n...",
  "pages": [
    {
      "slug": "background",
      "title": "Updated Background",
      "content": "# Background\n\nUpdated research..."
    },
    {
      "slug": "new-addendum",
      "title": "New Addendum",
      "content": "# New Section\n\nNew content..."
    }
  ],
  "editNote": "Added new addendum, updated background",
  "versionMode": "new"
}
```

| Field | Required | Description |
|-------|----------|-------------|
| `number` | Yes | The BEP number to update |
| `title` | No | Updated title |
| `content` | No* | Updated markdown content |
| `pages` | No* | Updated pages array (replaces all existing pages) |
| `editNote` | No | Note describing the changes |
| `versionMode` | No | `"new"` (default) creates a new version, `"current"` updates in place |

*At least one of `title`, `content`, or `pages` must be provided.

**Page Behavior on Update:**
- Pages with matching slugs are **updated**
- Pages with new slugs are **created**
- Pages that exist but aren't in the array are **deleted**
- To keep existing pages unchanged, omit the `pages` field entirely

#### Success Response

```json
{
  "success": true,
  "bepId": "abc123...",
  "number": 15,
  "formattedId": "BEP-015",
  "versionNumber": 3,
  "versionAction": "created",
  "pagesCreated": 1,
  "pagesUpdated": 1,
  "pagesDeleted": 0,
  "updatedBy": "Your Name",
  "url": "https://beps.boundaryml.com/beps/15"
}
```

### Pull All BEPs Endpoint

`GET /api/agent/beps/pull`

Download all BEPs as a ZIP archive. No authentication required.

#### Usage

```bash
# Download to a new timestamped folder (copy mode)
curl -o all-beps.zip "https://beps.boundaryml.com/api/agent/beps/pull"
unzip all-beps.zip -d all-beps-$(date +%Y%m%d)

# Download and replace existing folder (inplace mode)
curl -o all-beps.zip "https://beps.boundaryml.com/api/agent/beps/pull"
rm -rf ./all-beps && unzip all-beps.zip -d .
```

#### Response

Returns a ZIP file (`application/zip`) containing:

```
all-beps/
├── Claude.md                    # Main index with status-sorted list
├── NEW-BEP/
│   └── INSTRUCTIONS.md          # API usage instructions
├── BEP-001-proposal-slug/
│   ├── meta.json                # Metadata (status, version, pages)
│   ├── README.md                # Full proposal content
│   └── pages/                   # Additional pages (if any)
└── BEP-002-another-slug/
    └── ...
```

Headers:
- `Content-Type: application/zip`
- `Content-Disposition: attachment; filename="all-beps-YYYY-MM-DD.zip"`

---

## Export/Import

### Export Format

When you export a BEP, you get a ZIP file with this structure:

```
BEP-001/
├── README.md                 # Main content with inline comments embedded
├── pages/
│   ├── background.md         # Additional pages with comments
│   ├── tooling.md
│   └── background/           # One level of nesting supported
│       └── research.md       # Child of the "background" page (parentSlug)
├── AGENT_CONTEXT.md          # AI-friendly summary
├── metadata.json             # Machine-readable metadata
├── discussion/
│   ├── issues.md             # Open and resolved issues
│   └── decisions.md          # Recorded decisions
└── history/
    ├── versions.md           # Version history
    └── summaries.md          # AI-generated summaries
```

### Comment Embedding

Comments are embedded directly in the markdown content:

**Inline comments** appear next to the referenced text:
```markdown
**catch as an operator on blocks**.

<!-- INLINE_COMMENT
version: 3
line: 4
selected_text: "catch as an operator on blocks"
author: Dave
date: 2025-01-20
type: suggestion
status: open
-->
> Should we add an example showing operator precedence?
<!-- /INLINE_COMMENT -->
```

**General comments** appear at the end:
```markdown
---

<!-- GENERAL_COMMENTS -->

## Comments

### Concern by Alice (v2, 2025-01-15) [OUTDATED]
> This might confuse newcomers

<!-- /GENERAL_COMMENTS -->
```

### Import Workflow

1. Export a BEP
2. Edit the markdown files externally (IDE, AI agent, etc.)
3. Import the files back
4. A new version is created with clean content (comments stripped)
5. The new version starts with zero comments - users add fresh feedback

---

## AI Integration

The AI Assistant uses Claude (Sonnet 4) to help analyze and understand BEPs.

### Features

- **Version comparison**: "What changed between v2 and v5?"
- **Summarize changes**: Quick summary of what's different
- **List addressed concerns**: Find which concerns were resolved
- **Custom questions**: Ask anything about the BEP content

### How It Works

1. Open the AI Assistant panel on any BEP
2. Select versions to compare (optional)
3. Ask a question or use a quick action
4. Watch the streaming response

The AI has full context including:
- Content from both versions (if comparing)
- All comments from those versions
- Decisions and issues
- Version metadata

### Configuration

Set your Anthropic API key in the Convex dashboard:
1. Go to your Convex project
2. Navigate to Settings → Environment Variables
3. Add `ANTHROPIC_API_KEY` with your key

---

## Development

### Theming

Colors and dark mode are defined in `src/app/globals.css` with semantic tokens. See [docs/THEMING.md](docs/THEMING.md) for usage and extension guidelines.

### Markdown Code Block Tips

- Unlabeled fenced code blocks default to TypeScript highlighting (useful for BAML snippets).
- For ASCII/Unicode diagrams, use `text` or `plaintext` fences to preserve spacing/alignment:

  ````md
  ```text
  ┌───────┐
  │ Box   │
  └───────┘
  ```
  ````

### Available Scripts

```bash
# Development (runs Next.js + Convex in parallel)
bun run dev

# Run only Next.js
bun run dev:next

# Run only Convex
bun run dev:convex

# Build for production
bun run build

# Start production server
bun run start

# Run linting
bun run lint

# Check the BAML project
bun run baml:check

# Regenerate the ignored BAML v1 TypeScript SDK
bun run baml:generate
```

### Adding shadcn/ui Components

```bash
bunx --bun shadcn@latest add <component-name>
```

Components are added to `src/components/ui/`.

### Database Migrations

When you need to migrate data, create a migration in `convex/migrations.ts` and run it via a Convex action.

### Deploying

1. **Deploy Convex**
   ```bash
   bunx convex deploy
   ```

2. **Deploy Next.js** (e.g., to Vercel)
   - Connect your repository to Vercel
   - Set environment variables:
     - `NEXT_PUBLIC_CONVEX_URL` - Your production Convex URL
   - Deploy

3. **Set Convex environment variables**
   - In Convex dashboard, add `ANTHROPIC_API_KEY` to production

---

## Design Principles

1. **Data-first**: BEPs, comments, decisions are structured data, not files
2. **Real-time by default**: All data updates are live via Convex subscriptions
3. **AI as assistant, human as authority**: AI suggests, humans approve
4. **Version everything**: BEP content changes are tracked as versions
5. **Export-friendly**: Data can always be exported to markdown/git if needed

---

## License

[Add your license here]

---

## Contributing

[Add contribution guidelines here]
