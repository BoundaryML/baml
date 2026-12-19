# Boundary / BAML Website (`app-website`)

Next.js 15 + React 19 marketing and product website for Boundary / BAML, managed as a workspace package in `typescript2/`.

It links workspace packages from the `typescript2/` monorepo (`@b/pkg-playground`, `@b/pkg-grammar`, `@b/pkg-proto`, and `@b/bridge_wasm` from `../pkg-playground/wasm`).

## Getting Started

Run workspace setup from `typescript2/`:

```bash
# 1. Populate ../pkg-playground/wasm (choose one):
pnpm build:wasm
# or restore the pinned @boundaryml/bridge-wasm package from npm:
bash app-website/scripts/restore-bridge-wasm-from-npm.sh

# 2. Install workspace dependencies
pnpm install

# 3. Start the website dev server (runs ^generate for @b/pkg-proto first)
pnpm dev:website
```

You can also run `pnpm dev` directly inside `typescript2/app-website/` once `@b/pkg-proto` bindings have been generated (`pnpm --filter @b/pkg-proto generate`).

The development server runs at [http://localhost:3000](http://localhost:3000).

## Package Scripts

Run from `typescript2/app-website/` (or via `pnpm --filter app-website <script>` from `typescript2/`):

| Script | Command | Purpose |
| --- | --- | --- |
| `pnpm dev` | `next dev` | Start the local Next.js dev server |
| `pnpm build` | `next build` (+ `postbuild` sitemap via `next-sitemap.config.cjs`) | Build production bundle and sitemap |
| `pnpm start` | `next start` | Serve the production build |
| `pnpm typecheck` | `tsc --noEmit` | Run TypeScript type checking |
| `pnpm lint` | `next lint` | Run ESLint |
| `pnpm format` | `biome format` | Check formatting with Biome |
| `pnpm format:fix` | `pnpm format --write` | Auto-format files with Biome |
| `pnpm test` | `node --test ...` | Run Node unit tests in `tests/` (`baml-monarch.test.mjs`, `aiesyd26-questions.test.mjs`) |

## Project Structure

- `app/(home)/` — Main site pages (homepage `page.tsx`, `/blog`, `/quickstart`, `/pricing`, `/adopt`, `/eap`, `/podcast`, `/who-are-we`, `/how-baml-works`, etc.), shared layout (`layout.tsx`), styles (`globals.css`, `styles/`), and local fonts (`fonts.ts`, loading `Geist`, `Lexend`, `JetBrainsMono`, and `GeistPixel-Square` via `next/font/local`).
- `app/(aiesyd26)/` — AI Engineer Sydney 2026 workshop question board (`/aiesyd26/ask`, with redirect from `/ask`).
- `app/api/` — Route handlers (`/api/markdown-page`, `/api/og`, `/api/completion`, `/api/aiesyd26/*`).
- `content/` — Checked-in Markdown representations of landing pages served via `/api/markdown-page`.
- `blog-articles/` and `blog-releases/` — MDX blog and release posts (`scripts/new-post.ts` scaffolds new posts).
- `components/` — React UI and section components (`home/`, `landing/`, `magicui/`, `ui/`).
- `baml_src/` & `baml_client/` — BAML schema definitions and generated client (integrated via `@boundaryml/baml-nextjs-plugin` in `next.config.mjs`).
- `convex/` — Convex schema and backend functions.
- `middleware.ts` — Content negotiation and `.md` routing for Markdown landing pages.
- `next.config.mjs` — Redirects, rewrites (including PostHog relay `/relay-JkOu/*`), webpack loaders, and `outputFileTracingIncludes`.

## HTML and Markdown Content Parity

`middleware.ts`, `lib/markdown-pages.ts`, and `app/api/markdown-page/route.ts` serve checked-in Markdown files from `content/`:

| Route(s) | Markdown file | Notes |
| --- | --- | --- |
| `/index.md` | `content/index.md` | `middleware.ts` matches `/index.md` directly (not `/`) |
| `/quickstart`, `/quickstart.md` | `content/quickstart.md` | Non-`.md` route negotiates Markdown via `Accept` |
| `/explore`, `/explore.md` | `content/explore.md` | Non-`.md` route negotiates Markdown; HTML requests redirect to `/` in `next.config.mjs` |
| `/pricing`, `/pricing.md` | `content/pricing.md` | Non-`.md` route negotiates Markdown via `Accept` |

For the non-`.md` routes registered in `middleware.ts`, plain curl requests (`Accept: */*`), empty `Accept` headers, and `Accept: text/markdown` are rewritten to `/api/markdown-page`. HTML responses include `Vary: Accept` and a `Link: <...>; rel="alternate"; type="text/markdown"` header.

Treat each React page and its corresponding Markdown file as two representations of the same content. Any substantive copy, command, claim, link, example, or availability change must update both in the same change. Markdown should preserve all useful context—replace interactive editors, playgrounds, diagrams, and animations with complete prose and code fallbacks, never placeholders such as `"Loading…"`.

## Environment Variables

Copy `.env.example` to `.env.local` and configure only the variables needed for the features you are working on (validated in `lib/env.ts`):

- **Analytics**: `NEXT_PUBLIC_APP_ENV`, `NEXT_PUBLIC_POSTHOG_KEY`, `NEXT_PUBLIC_POSTHOG_HOST`
- **`/eap` onboarding page**: `LUMA_API_KEY` (see `LUMA_API_SETUP.md`), `NOTION_EAP_TOKEN`, `NOTION_EAP_DATA_SOURCE_ID`
- **`/aiesyd26/ask` question board**: `KV_REST_API_URL`, `KV_REST_API_TOKEN`, `AIESYD26_ADMIN_PASSWORD`
- **LLM demos / BAML clients (`baml_src/clients.baml`)**: `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`

## Deployment (Vercel)

Deployment is configured in `vercel.json`:

- **Install (`scripts/vercel-install.sh`)**: restores `@boundaryml/bridge-wasm` into `../pkg-playground/wasm` from npm (pinned in `../pkg-playground/wasm.version`) and runs `pnpm install --frozen-lockfile --prod=false` from `typescript2/`.
- **Build (`scripts/vercel-build.sh`)**: restores `bridge_wasm`, restores or regenerates `@b/pkg-proto` generated files (cached in `.next/cache/pkg_proto_generated`), installs workspace dependencies, and runs `pnpm build`.
