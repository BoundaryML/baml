# app-promptfiddle

Static notice served at promptfiddle.com now that PromptFiddle has been removed.
Every path, including old shared links, shows `public/index.html`.

There is no build step. `vercel.json` overrides the build settings stored on the
`promptfiddle2` Vercel project, which date from the old Next.js app.

The logo, favicons and landscape in `public/` are copied from
[BoundaryML/brand](https://github.com/BoundaryML/brand) v1.1.0 (the landscape is
resized). The page follows the BAML half of its `design.md`. Geist and Lexend are
self-hosted under the SIL Open Font License; the licenses sit beside them in
`public/fonts/`.
