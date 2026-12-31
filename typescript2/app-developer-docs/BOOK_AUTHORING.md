# Book authoring and validation

The BAML book uses the `app-developer-docs` authored MDX pipeline (`fumadocs-mdx` and Next.js). There is no separate mdBook build.

## Prose and style

Use direct, concise prose. Avoid em dashes; use a sentence, colon, or parentheses instead.

- Name a concrete task or state a language rule in descriptions, introductions, cards, and metadata.
- Cut meta-narration about the page itself ("this page explains," "what carries over and what changes," "a focused example") and do not advertise validation machinery to readers ("canonical checked source," "checked stages").
- Express setup and replacement instructions as reader actions.
- Replace vague advice ("harden the boundary") with the specific test, error handler, or validation the reader should add.

### LLM prompt examples

- Build model calls with `ai.FunctionSpec` inside ordinary functions rather than legacy `client`/`prompt` function bodies.
- Use concrete client values (such as `openai.ResponsesClient.new(...)`) instead of provider/model string shorthand. Declare a named client when examples share configuration.
- Use `snake_case` for BAML function names, including functions that call a model. To override the provider for one LLM call, give the function a `client: ai.Client? = null` parameter and pass it to `spec.call`.
- Put task instructions and `${ctx.output_format()}` in the system message. Keep user-supplied text, questions, and images in user messages.

## Add a chapter

1. Add `content/baml/book/<slug>.mdx` (or `content/baml/book/<slug>/default.mdx` if the chapter has multiple perspectives) with `title`, `description` beginning with the outline's chapter number (for example `Chapter 3 · ...`), and `breadcrumbs`. Use the outline's chapter numbers even while earlier chapters are unpublished.
2. Add `app/baml/book/<slug>/page.tsx` using `AuthoredPage` and `authoredMetadata` from `@/components/authored-page`.
3. Add the chapter to the `Book` branch in `lib/navigation.ts` in reading order. This drives sidebar navigation, authored search, and previous/next links across published pages.
4. Update `content/baml/book/index.mdx` and `expectedAuthoredRoutes` in `tests/authored-content.test.ts`. Link only to published routes; keep unpublished chapters in the landing-page outline as plain text, and mention future prerequisites by concept rather than creating stub pages.
5. Put executable BAML in `content/code/standalone` or `content/code/projects` and embed it with `BamlSnippet` or `BamlProject`. Raw `baml` fenced code blocks in MDX are rejected by `tests/authored-content.test.ts`. Keep each incremental stage's dependency or replacement relationship explicit in prose.

## Book perspectives

Every book page renders a **Reading perspective** selector via `AuthoredPage` (`components/authored-page.tsx`) and `BookPerspectiveSelector` (`components/book-chapter.tsx`). Registered perspectives are defined in `bookPerspectiveDefinitions` in `lib/content/book-perspectives.ts` (currently `default` for **Start with the basics** and `typescript` for **Coming from TypeScript**).

The selected preference is stored in the `baml-book-perspective` cookie scoped to `/baml/book`. `app/baml/book/layout.tsx` reads that cookie on the server so book routes render the preferred perspective without flashing. Non-book routes keep their normal rendering.

A chapter is either a single shared MDX file or a directory of perspective files:

```text
content/baml/book/
├── index.mdx
├── common-programming-concepts/
│   ├── default.mdx
│   └── typescript.mdx
├── concurrency.mdx
├── errors.mdx
├── interfaces.mdx
└── patterns.mdx
```

Layout rules enforced by `lib/content/book-layout.ts` and `lib/content/source.ts`:

- `<chapter>.mdx` is shared across all perspectives.
- `<chapter>/default.mdx` is required for any chapter directory.
- `<chapter>/<perspective>.mdx` provides an alternate perspective; its filename stem must match a key in `bookPerspectiveDefinitions`.
- A chapter cannot have both `<chapter>.mdx` and `<chapter>/`.
- Nested directories and `index.mdx` inside chapter directories are invalid. The book landing page stays at `content/baml/book/index.mdx`.

When a reader's preferred perspective is unavailable for a chapter, the page falls back silently to the shared or `default.mdx` body while preserving the preference. An explicit `?perspective=typescript` (or `default`) query parameter overrides the preference for that page without overwriting the cookie; selecting an option in the UI saves the cookie.

### Add a perspective to a chapter

Move `<chapter>.mdx` to `<chapter>/default.mdx` with its existing frontmatter, then add `<chapter>/<perspective>.mdx` alongside it:

```mdx
---
title: Common programming concepts
description: Chapter 3 · Variables, types, functions, and control flow.
sectionKeys:
  variables: variables
---

## Variables

Explain which habits transfer and which rules differ.
```

Frontmatter and routing rules (`lib/content/book-perspective-schema.ts`):

- The directory determines the chapter route and the filename determines the perspective. Both schemas are strict: do not add `chapter` or `perspective` frontmatter.
- `default.mdx` requires `title`, `description`, and `breadcrumbs`. Alternate perspectives require `title` and may omit `description` and `breadcrumbs` to inherit from `default.mdx`.
- Breadcrumbs, sidebar navigation, and canonical page metadata come from the default version. All perspectives share `/baml/book/<chapter>` with no separate routes or navigation entries; converting `<chapter>.mdx` into `<chapter>/default.mdx` requires no route or navigation changes.
- Each perspective supplies its own body and generated table of contents. Only the active perspective is mounted in the DOM, so copy-page, keyboard navigation, and assistive technology see that version.
- Reuse canonical snippet IDs with `BamlProject`, `CodeExample`, and `LanguageTabs`. Switching example-language tabs does not change the reader's book perspective.

### Preserve the reader's place across switches

Matching heading IDs map automatically when a reader switches perspectives. When equivalent sections use different headings, add `sectionKeys` to **both** files, mapping semantic concept keys (`^[a-z][a-z0-9-]*$`) to each file's generated heading ID:

```yaml
# default.mdx
sectionKeys:
  variables: variables-and-mutability

# typescript.mdx
sectionKeys:
  variables: variables
```

Every mapped heading ID must exist in that file's TOC, and a heading cannot be referenced by more than one key (`validateBookVersions` in `lib/content/book-perspectives.ts`). If no counterpart exists, switching moves to the top of the chapter. Changing the preference on a chapter whose rendered body does not change keeps the reader's scroll position.

### Register a new perspective

Add an entry to `bookPerspectiveDefinitions` in `lib/content/book-perspectives.ts` with `label`, `shortLabel`, and a local `logo`, then add `<chapter>/<new-perspective>.mdx` wherever that perspective applies. The layout validator, query parser, and UI selector all read from that registry.

### Write experienced-reader perspectives

Tailor alternate perspectives to what the reader already knows. Classify individual concepts rather than grouping an entire chapter into buckets:

- `kind="same"`: behavior that transfers unchanged. Renders as a collapsed disclosure row with the summary visible.
- `kind="added"`: a capability BAML adds, such as a block producing a value.
- `kind="removed"`: source-language syntax BAML does not support; show its replacement.
- `kind="modified"`: a familiar concept with changed syntax or behavior.

`BookPerspectiveSelector` automatically renders `PerspectiveKey` whenever a non-default perspective is active; do not add a key inside chapter MDX.

Use the MDX components from `components/perspective-note.tsx` and `components/code-comparison.tsx`:

- Wrap a single-kind section in `<PerspectiveSection kind="added|removed|modified">`. The first child must be a Markdown heading (it supplies the anchor, TOC entry, and inline badge, with a colored vertical bar spanning the section).
- For sections containing multiple kinds of changes, wrap each changed item in `<PerspectiveNote kind="same|added|removed|modified" summary="...">`. Use `kind="same"` for collapsed notes without a vertical bar.
- Use `<CodeComparison from="TypeScript">` with two child elements: familiar code first, canonical BAML excerpt second. Use inline pairs or small tables for one-token differences.

```mdx
<PerspectiveSection kind="added">

## Blocks

Comparison and a short explanation.

</PerspectiveSection>

<PerspectiveNote kind="same" summary="Early return exits the function">

Optional explanation and example.

</PerspectiveNote>
```

Keep experienced-reader prose tight:

- Use short topic headings ("Variables," "Functions," "Blocks") and brief `summary` strings that describe similarity, not quality.
- Lead each modified or removed concept with one short sentence stating the exact difference before the code or table (for example: "BAML's `for...in` visits values, like TypeScript's `for...of`."). Do not repeat the same rule after the example.
- Keep each comparison to one difference and minimal examples (typically two to six lines) with matching names and values across languages. Put local explanations in code comments beside the relevant line, and leave extended explanations in `default.mdx`.
- Keep exceptions outside collapsed `kind="same"` notes.

## Language comparisons and annotated SVGs

Use `LanguageTabs` (`components/language-tabs.tsx`) for multi-language comparisons. Pass one `<div>` panel per language in the same order as `languages`:

```mdx
<LanguageTabs languages={["TypeScript", "Effect.ts", "Rust"]}>
  <div>TypeScript examples and explanations</div>
  <div>Effect.ts examples and explanations</div>
  <div>Rust examples and explanations</div>
</LanguageTabs>
```

- Put panel subheadings in `<p className="language-tabs-heading">` so hidden panels do not add duplicate TOC entries.
- When introducing BAML alongside comparison languages, show BAML separately after the tabs.
- Follow comparison examples with compact "New concepts introduced" tables (`<div className="new-concepts">`, columns `Word` and `What it means`), defining concepts when first introduced per language and noting in one sentence when a call adds none. Treat BAML and comparison languages neutrally (no Good/Trade-off ratings) following Google's [developer documentation style guide](https://developers.google.com/style/tone).
- For error-handling comparisons, show an unhandled call before recovery, include idiomatic propagation (such as Rust's `?` and Effect's `yield*`), and have callers use the successful value rather than merely forwarding it.

The logo registry is `languageTabDefinitions` in `lib/content/language-tabs.ts` (`BAML`, `Effect.ts`, `Rust`, `TypeScript`). Add a local logo under `public/languages/` and a catalog entry before adding another language; unregistered names throw during rendering. TypeScript and Rust SVGs are reused from `typescript2/app-website/public/logos`; Effect's monochrome logomark comes from `Effect-TS/website` (`bf4625446a02894046b6937a317dde2cde115fe7`, `apps/web/public/assets/effect-logo/logo-symbol/effect-logomark-black.svg`).

### Annotated code SVGs

To render annotated code with a toggle to plain syntax-highlighted code (both views copy the original unannotated source):

1. Wrap a `typescript` or `rust` fence in `<CodeExample language="typescript" annotation="my-id">` or pass `annotation="my-id"` on `<BamlProject id="..." file="..." regions={["..."]} annotation="my-id" />`.
2. Add the annotation spec under the same ID in `lib/snippets/annotation-specs.ts`. Each entry specifies exact `text`, concise `label`, `kind` (`success`, `syntax`, or `recovery`), optional `mark` (`underbrace`, `circle`, `bracket`, or `left-bar`), and optional 1-based `occurrence` for repeated text.
3. Regenerate assets from `typescript2/`:

```sh
pnpm --filter app-developer-docs docs:annotations:generate
```

The generator (`scripts/generate-code-annotations.ts`) extracts source blocks from MDX fences and canonical BAML regions, writes light and dark SVGs with embedded Geist fonts to `public/book/annotations/`, updates `lib/snippets/annotation-manifest.json`, and copies `FONT-LICENSE.txt`. `docs:authored:validate` runs `tests/code-annotations.test.ts` to verify every checked-in SVG and manifest entry matches freshly rendered output, and `AnnotatedSnippet` rejects stale source hashes at render time.

## Canonical code excerpts and failure fixtures

Put standalone snippets in `content/code/standalone/` (`<BamlSnippet id="..." region="..." />`, default region `example`) and multi-file projects in `content/code/projects/` (`<BamlProject id="..." />`).

A project excerpt compiles the full project as one unit while displaying a selected file and regions:

```mdx
<BamlProject id="listing-08-01" file="baml_src/main.baml" regions={["excerpt-01"]} />
```

Directive rules (`lib/snippets/parser.ts`):

- Mark regions with `// docs:start <name>` and `// docs:end <name>`. Regions may nest, and multiple requested regions display in the order listed. Duplicate names, crossed boundaries, unknown `// docs:` directives, missing files, and missing regions fail validation.
- Omitting `file` displays the whole project. Metadata blocks and region markers are stripped from displayed code.
- Expected compiler failures declare a single `// docs:meta` ... `// docs:endmeta` YAML block in one project source file:

```baml
// docs:meta
// expect:
//   status: failure
//   diagnostics:
//     - code: E0001
//       messageContains: "expected"
// docs:endmeta
```

Failure fixtures are checked with `baml check` during `docs:snippets:validate` and skipped during test execution in `docs:book:validate`. Label inferred signatures and terminal diagnostics as output rather than executable BAML. Chapter 8's displayed inferred signatures in `content/baml/book/errors.mdx` are checked against `baml describe <name> --output-format json` by `scripts/validate-book-behavior.ts`.

## Validation commands and CI

Run app checks from `typescript2/`:

```sh
pnpm --filter app-developer-docs docs:authored:validate
pnpm --filter app-developer-docs docs:routes:validate
pnpm --filter app-developer-docs lint
pnpm --filter app-developer-docs test
pnpm --filter app-developer-docs typecheck
pnpm --filter app-developer-docs build
```

For compiler-backed checks, build the current CLI from `baml_language/`:

```sh
cargo build -p baml_cli --bin baml-cli
```

Then run snippet compilation and book behavior checks from `typescript2/`, passing the built binary via `BAML_BINARY` (absolute path) or `--baml-bin`:

```sh
BAML_BINARY="$PWD/../baml_language/target/debug/baml-cli" \
  pnpm --filter app-developer-docs docs:snippets:validate

BAML_BINARY="$PWD/../baml_language/target/debug/baml-cli" \
  pnpm --filter app-developer-docs docs:book:validate
```

`docs:book:validate` (`scripts/validate-book-behavior.ts`) executes tests in every passing project under `content/code/projects/` that contains `test "..."` blocks (except projects listed in `pendingNativeRuntimeProjects`, which are still type-checked by `docs:snippets:validate`), requires a nonzero passing test count with zero failures, and validates Chapter 8's inferred signatures via `describe <name> --output-format json`.

Cross-package mounted-interface diagnostics used by the Interfaces chapter live in `baml_language/crates/baml_tests/baml_src/compiler/mounted_interface_diagnostics/` and can be run directly from `baml_language/`:

```sh
target/debug/baml-cli test --project-dir crates/baml_tests/baml_src -i root.compiler.mounted_interface_diagnostics
```

In GitHub Actions:

- `.github/workflows/developer-docs.yml` runs `lint`, `test`, `typecheck`, `build`, `docs:authored:validate`, `docs:routes:validate`, database integration, and SSR HTTP checks when `typescript2/app-developer-docs/**` or grammar/workspace files change.
- `.github/workflows/ci.yaml` invokes `.github/workflows/compiler-tests.reusable.yaml` (directly for docs-only changes via `documentation-snippets`, and via `.github/workflows/cargo-tests.reusable.yaml` when compiler code changes or on `main`), which runs `docs:snippets:validate` and `docs:book:validate` against the freshly built `baml-cli`.
