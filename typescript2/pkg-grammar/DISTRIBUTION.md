# BAML syntax highlighting: how it works and how to help

Everything about where highlighting for `.baml` files comes from — for anyone
who wants to use it in their own site or editor, fix a highlighting bug, or
bring BAML support to a tool that doesn't have it yet. Per-registry status is
tracked in [`mirror/SUPPORT.md`](mirror/SUPPORT.md).

## Use it in your own project

- **Shiki / VitePress / Astro / docs sites**: `npm install @boundaryml/baml-grammar`
  — the default export is a ready-to-use Shiki `LanguageRegistration`. Works
  with `@shikijs/monaco` for Monaco editors too.
- **highlight.js sites**: `npm install highlight.js @boundaryml/baml-highlightjs`
  (ESM default export), or load `dist/baml.js` from a CDN after highlight.js
  and it self-registers `baml` on `globalThis.hljs`.
- **Neovim / Helix / Zed**: the tree-sitter grammar lives at
  [BoundaryML/baml-treesitter](https://github.com/BoundaryML/baml-treesitter)
  (generated parser and `queries/` included) — pin a commit and point your
  config at it.
- **Anything TextMate-, Sublime-, or KDE-compatible**:
  [BoundaryML/textMate-baml](https://github.com/BoundaryML/textMate-baml)
  contains `grammars/baml.tmLanguage.json`, `grammars/baml.sublime-syntax`,
  `syntaxes/baml.xml`, and `language-configuration.json`.

## Where changes go

All grammars are maintained in this monorepo under `typescript2/`:

- `typescript2/pkg-grammar` (`@b/pkg-grammar`) — TextMate (`src/baml.ts` →
  `baml.tmLanguage.json`), Sublime (`baml.sublime-syntax`), and KDE
  (`syntaxes/baml.xml`), plus local sync to `typescript2/app-vscode-ext`.
- `typescript2/pkg-grammar-hljs` (`@b/pkg-grammar-hljs`) — highlight.js
  language definition (`src/baml.js`).
- `typescript2/pkg-grammar-treesitter` (`@b/pkg-grammar-treesitter`) —
  tree-sitter grammar (`grammar.js`, `queries/*.scm`).

The GitHub mirror repos are read-only build artifacts that CI regenerates, so
highlighting fixes are always PRs to **this repo**, never to a mirror.

```text
BoundaryML/baml (PRs welcome here; CI fans out on merge to the default branch)
├─ typescript2/pkg-grammar            → BoundaryML/textMate-baml
│    npm @boundaryml/baml-grammar · Linguist submodule · Shiki source URL
│    grammars/baml.sublime-syntax (bat, Sublime) · syntaxes/baml.xml (KDE)
│    samples/baml.sample
├─ typescript2/pkg-grammar-hljs       → BoundaryML/baml-highlightjs
│    npm @boundaryml/baml-highlightjs (ESM src/baml.js + CDN dist/baml.js)
└─ typescript2/pkg-grammar-treesitter → BoundaryML/baml-treesitter
     git-pinned (Neovim / Zed / Helix)
```

Every port is tested against the shared fixtures in
`typescript2/pkg-grammar/tests/fixtures/*.baml`. Two CI jobs in
`.github/workflows/ci.yaml` gate grammar PRs:

- **`grammar-tests`**: builds `@b/pkg-grammar`, verifies committed artifacts
  in `typescript2/pkg-grammar` and `typescript2/app-vscode-ext` match `src/`,
  and runs test suites for `@b/pkg-grammar`, `@b/pkg-grammar-hljs`, and
  `@b/pkg-grammar-treesitter` (including parsing every fixture with zero
  `ERROR`/`MISSING` nodes). When the language grows, adding a fixture shows
  which ports need a matching update.
- **`linguist-compile-gate`**: compiles the freshly built TextMate grammar
  with `github-linguist/linguist`'s grammar compiler so regex changes cannot
  silently break `.baml` highlighting on github.com.

`typescript2/pkg-grammar/tests/fixtures/showcase__golden_sample.baml`
(mirrored into `BoundaryML/textMate-baml` as `samples/baml.sample`) is the
canonical showcase file for external grammar registries.

## Integrations that are live, and ones looking for an owner

Most consumers stay up to date automatically once connected; connecting a new
one is usually a single small PR to the upstream project. If you'd like to
pick one up, open an issue and we'll happily support you through it.

| Consumer | How it stays current | State |
| --- | --- | --- |
| VS Code / Cursor (BAML extension) | synced from `pkg-grammar` into `typescript2/app-vscode-ext` on build | ✅ live |
| github.com (Linguist) | vendors `textMate-baml` as a submodule; bumped automatically | ✅ live |
| npm `@boundaryml/baml-grammar` / `@boundaryml/baml-highlightjs` | auto-published by the mirrors on every grammar change | ✅ live |
| Shiki (VitePress, Astro, most docs frameworks) | refetches the mirror weekly once registered | open — one-time PR to [shikijs/textmate-grammars-themes](https://github.com/shikijs/textmate-grammars-themes) (`sources-grammars.ts` entry + `samples/baml.sample`) |
| highlight.js language listing | npm/CDN already work; listing helps people find it | open — PR adding `@boundaryml/baml-highlightjs` to hljs `SUPPORTED_LANGUAGES.md` |
| bat / delta (syntect) | submodules `grammars/baml.sublime-syntax` pinned to a `v*` tag | open — PR to `sharkdp/bat` |
| Sublime Text | Package Control pulls our `v*` version tags once registered | open — registration PR |
| Kate / Pandoc (KSyntaxHighlighting) | `syntaxes/baml.xml` is ready in `textMate-baml` | open — upstream MR to KDE |
| Neovim (nvim-treesitter) | their bot bumps parser revisions after registration | open — parser-config PR |
| Helix | pins a `baml-treesitter` rev in `languages.toml` | open — PR |
| Zed | `BoundaryML/zed-baml` pins a grammar commit | open — move the pin from the old `tree-sitter-baml` to `baml-treesitter` |
| Pygments → Chroma (Sphinx/MkDocs; Hugo/Gitea) | hand-written lexer upstream; Chroma can convert from Pygments | open — the meatiest one; validate against `tests/fixtures/` |
| Rouge (GitLab, Jekyll) | hand-written lexer upstream | open |
| Docusaurus (Prism) | Prism is frozen upstream; a `prism-react-renderer` snippet covers it | open — docs page |
| GtkSourceView, Vim, Emacs, micro/nano/Notepad++ | one-off syntax files | open — great first contributions |

## Maintainer notes

- **Sync workflow**: `.github/workflows/sync-grammar-mirror.yml` runs three
  independent jobs (`sync-textmate`, `sync-highlightjs`, `sync-treesitter`) on
  pushes to the repository default branch (`main` or `canary`) that touch any
  of the three grammar packages, `.github/actions/setup-node2/**`, or the
  workflow itself (and supports `workflow_dispatch`).
- **Authentication**: all three sync jobs run in the
  `infisical-github-baml-language-release` GitHub Actions environment and
  authenticate to the mirror repos over HTTPS via
  `GH_TOKEN: ${{ secrets.SAM_GITHUB_BOUNDARYML_READWRITE2 }}` (`gh auth setup-git`).
- **Mirror assembly**: each grammar package's `scripts/assemble-mirror.mjs`
  emits the complete desired state of its mirror, and the sync workflow runs
  `rsync -a --delete --exclude .git` over the mirror checkout. To add or
  change a file in a mirror, edit its `scripts/assemble-mirror.mjs` and
  `mirror/` templates.
- **Versioning, tagging, and npm OIDC publishing**:
  - For `textMate-baml` and `baml-highlightjs`, every content change bumps the
    patch version above `max(npm latest, mirror package.json)`, commits, tags
    `v<version>`, and pushes `main` and the tag atomically (`git push --atomic`).
    Version tags are pinned by `bat`, Package Control, and Linguist.
  - Pushing to `main` triggers each mirror's `.github/workflows/publish.yml`,
    which smoke-tests the artifacts and publishes via npm OIDC trusted
    publishing (requires `npm >= 11.5.1`). The monorepo sync job then polls
    npm for up to 10 minutes to verify the new version landed.
  - A brand-new npm package cannot be created via OIDC: run
    `npm publish --access public` once manually from a mirror checkout, then
    configure the trusted publisher (`publish.yml`) in the npm package settings.
  - `baml-treesitter` is not published to npm or version-tagged; it pushes
    directly to `main` for commit-pinned consumers.
- **Naming & legacy repos**:
  - `BoundaryML/textMate-baml` predates the `baml-*` mirror naming. Renaming
    it to `baml-textmate` is fine (GitHub redirects), but coordinate it with
    updating Linguist's submodule URL and Shiki's source URL.
  - The old `BoundaryML/tree-sitter-baml` repo (pre-dates the expression
    language) stays as-is until `baml-treesitter` is proven in
    `BoundaryML/zed-baml`, then gets archived with a pointer.
