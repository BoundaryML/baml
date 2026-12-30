# CLAUDE.md

Guidance for coding agents working in `typescript2/app-website` (the Boundary / BAML marketing site, `boundaryml.com`).

## Project Overview

Next.js 15 (App Router) marketing site in the `typescript2/` pnpm monorepo. Uses TypeScript (strict), React 19, TailwindCSS v4 (`@tailwindcss/postcss`), `@boundaryml/brand`, PostHog analytics, Convex, and Biome (shared config at `../biome.json`).

## Development Commands

Run inside `typescript2/app-website/` (or from `typescript2/` with `pnpm dev:website`):

```bash
# Development
pnpm dev          # Start Next.js dev server (http://localhost:3000)

# Build & Production
pnpm build        # Production build (postbuild runs next-sitemap)
pnpm start        # Start production server

# Quality & Tests
node --test --experimental-strip-types tests/aiesyd26-questions.test.mjs  # `pnpm test` also runs legacy tests/baml-monarch.test.mjs (currently failing due to removed Monarch imports)
pnpm typecheck    # TypeScript check (tsc --noEmit)
pnpm lint         # Next.js ESLint
pnpm format       # Biome format check
pnpm format:fix   # Biome format --write
```

Notes:
- `next.config.mjs` sets `eslint.ignoreDuringBuilds: true` and `typescript.ignoreBuildErrors: true`, so run `pnpm typecheck` and Biome (`pnpm --dir .. format` / `format:fix`) explicitly before shipping.
- Vercel deploys run `scripts/vercel-install.sh` and `scripts/vercel-build.sh` (configured in `vercel.json`), installing dependencies from `typescript2/` (`pnpm install --frozen-lockfile --prod=false`) so workspace dependencies resolve before running `pnpm build`.

## Architecture & Structure

### App Router (`app/`)
- `app/(home)/` — Main Boundary site under one root `layout.tsx` and `globals.css`, using the `@boundaryml/brand` BAML lane (`data-theme="dark"`, Clover accent), local fonts in `app/(home)/fonts/` (loaded by `fonts.ts`), and section stylesheets in `app/(home)/styles/`.
  - Routes include `/` (`page.tsx`), `/adopt`, `/blog` (`/blog/[slug]`, `/blog/rss.xml`), `/eap`, `/fight-slop-with-slop`, `/how-baml-works`, `/podcast` (`/podcast/[slug]`), `/pricing`, `/privacy-policy`, `/quickstart`, `/techdocs`, `/tos`, `/who-are-we`, plus unlinked/non-indexed pages (`/sheep-council`, `/logo-ideas`) and `/baml` (dev-only; redirected to `/` in production via `next.config.mjs`).
  - Pages other than `/` and `/blog` wrap themselves in `PageShell` (`components/home/page-shell.tsx`) for the shared nav, footer, and `SectionViews`. Blog routes use `BlogShell` (`app/(home)/blog/_lib/shell.tsx`).
  - `components/home/nav.tsx` renders `EarlyAccessBanner`, `PlatformMenu` (`components/home/nav-menu.tsx` — Platform: `/`, `/quickstart`, `/adopt`, `/how-baml-works`; Resources: `/docs`, `/blog`, `/podcast`, `/discord`, `/who-are-we`), `/pricing`, `/quickstart`, and `Socials`.
  - `components/home/footer.tsx` renders three columns — Platform (`/`, `/quickstart`, `/adopt`, `/how-baml-works`, `/pricing`, `/eap`), Resources (`/blog`, `/podcast`, `/who-are-we`), and Community (GitHub, Discord, YouTube) — plus `/privacy-policy`.
- `app/(aiesyd26)/` — AI Engineer Sydney 2026 workshop question board (`/aiesyd26/ask`, short link `/ask` via redirect), with its own root layout styled to match the static workshop guide (`public/aiesyd26.html`, rewritten at `/aiesyd26`). The slide deck is static HTML/JS in `public/aiesyd26/` (`deck.html`, rewritten at `/aiesyd26/deck`).
- `app/global-not-found.tsx` — 404 page (`experimental.globalNotFound: true`) rendering its own `<html>` document with the same fonts, `globals.css`, and `PageShell`.
- `app/api/` & `app/actions/` — Route handlers (`/api/aiesyd26/*`, `/api/completion`, `/api/markdown-page`, `/api/og`) and server actions (`baml-sandbox.ts`, `signup.ts`).
- `app/_lib/` — Site configuration (`config.tsx`) and metadata helpers (`metadata.ts`).

### Content & Markdown Parity
- **Blog**: Markdown/MDX posts live in `blog-articles/` (`article`) and `blog-releases/` (`release`), loaded by `app/(home)/blog/_lib/get-posts.ts` and rendered with helpers in `lib/mdx/`.
- **HTML / Markdown parity**: `content/*.md` holds checked-in Markdown versions (`index.md`, `quickstart.md`, `explore.md`, `pricing.md`, plus unpublished `baml.md`), served via `middleware.ts`, `lib/markdown-pages.ts`, and `app/api/markdown-page/route.ts` for `/index.md`, `/explore.md`, and `.md` URLs, or `Accept: text/markdown` / plain `curl` requests on `/quickstart` and `/pricing` (`/explore` redirects to `/` in `next.config.mjs` before middleware runs, so only `/explore.md` serves Markdown). Update both the React page and its `content/*.md` counterpart in the same change when editing substantive copy, commands, or links.

### Component Organization (`components/`)
- `components/home/` — Homepage sections, `Nav`, `Footer`, `PageShell`, syntax highlighting (`code.tsx`), and analytics helpers (`analytics.ts` exports `section()` / `SECTION_ATTR` to tag sections with `data-ph-capture-attribute-section` for PostHog; `track.tsx` sends `boundary_*` events via `track()`, `SectionViews`, and `CtaClicks`).
- `components/adopt/`, `components/pricing/`, `components/playground/` — Feature-specific sections (e.g., `components/playground/live-code.tsx` renders static syntax-highlighted BAML code blocks).
- `components/ui/`, `components/magicui/`, `components/og/`, `components/hooks/` — Base shadcn/ui primitives, animations, OG image assets/components, and React hooks.

### BAML, Workspace & Backend Integration
- **Workspace package**: Consumes `@b/pkg-grammar` (`baml.tmLanguage.json` used for syntax highlighting in `lib/mdx/rehype-highlight-code.ts` and `components/adopt/highlight.ts`).
- **`baml_src/`**: BAML definitions (`clients.baml`, `generators.baml`, `completion.baml`, `convert-to-markdown.baml`, `rag.baml`, `resume.baml`) generating `baml_client/`, integrated via `withBaml()` in `next.config.mjs` (used by `app/api/completion/route.ts`).
- **`convex/`**: Convex schema and backend functions (`council.ts`, `slopPledges.ts`, `bamlcodeFeedback.ts`, plus `loops.ts` and `discord.ts` onboarding hooks) used by `/sheep-council` and `/fight-slop-with-slop`.

## Key Development Patterns

### Styling & Assets
- TailwindCSS v4 via `postcss.config.mjs` (`@tailwindcss/postcss`) and `@boundaryml/brand/tokens.css` imported in `app/(home)/globals.css`.
- The main site runs dark-only (`data-theme="dark"` on `<html>` in `app/(home)/layout.tsx`).
- Class merging uses `cn()` from `@/lib/utils`.
- Remote images are allowlisted in `next.config.mjs` (`images.remotePatterns`).

### Code Style & Conventions
- Governed by `../biome.json` (`typescript2/biome.json`):
  - 2-space indentation, single quotes, semicolons, trailing commas
  - ESM only (`noCommonJs: error`), `noExplicitAny: error`, `noUnusedImports: error` (`noUnusedVariables: warn`)
  - `kebab-case` filenames (`useFilenamingConvention: error`)
  - Auto-sorted imports, JSX attributes, object keys, and CSS properties
- TypeScript `strict: true` with path alias `@/*` mapping to `typescript2/app-website/*` (`tsconfig.json`).

## Environment Variables

Defined in `.env.example` and validated in `lib/env.ts` (plus feature-specific vars read directly from `process.env`):
- **Analytics**: `NEXT_PUBLIC_APP_ENV`, `NEXT_PUBLIC_POSTHOG_KEY`, `NEXT_PUBLIC_POSTHOG_HOST` (defaults to `/relay-JkOu`, proxied in `next.config.mjs`)
- **`/eap` onboarding & signup**: `LUMA_API_KEY`, `NOTION_EAP_TOKEN`, `NOTION_EAP_DATA_SOURCE_ID`
- **`/aiesyd26/ask` question board**: `KV_REST_API_URL` (or `UPSTASH_REDIS_REST_URL`), `KV_REST_API_TOKEN` (or `UPSTASH_REDIS_REST_TOKEN`), `AIESYD26_ADMIN_PASSWORD` (if you copied `.env.example` to `.env.local`, remove the empty `KV_REST_API_URL` and `KV_REST_API_TOKEN` entries when using the `UPSTASH_REDIS_REST_*` alternatives so `getRedis()` falls back to them)
- **Convex (`/sheep-council`, `/fight-slop-with-slop`)**: `NEXT_PUBLIC_CONVEX_URL` (and Convex-side `SHEEP_COUNCIL_PASSWORD`, `LOOPS_*`, `DISCORD_*`)
- **LLM completions (`/api/completion` / `baml_src`)**: `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`
