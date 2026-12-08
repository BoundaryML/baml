import { readFileSync } from 'node:fs';
import path from 'node:path';
import { useId } from 'react';
import { PlayOnView } from './play-on-view';

/** Inlines an SVG from `public/` so its own CSS animations can run, and starts them
 *  (by setting `data-play` on a wrapper) once the figure scrolls into view. The SVG's
 *  styles should key animations on `[data-play]` and wrap them in
 *  `prefers-reduced-motion: no-preference`; as an <img> it should still read as a still image. */
export function AnimatedSvg({ alt, src }: { alt: string; src: string }) {
  // Several inlined SVGs share one document, so give each its own ids.
  const prefix = useId().replace(/[^a-zA-Z0-9]/g, '');
  const svg = readFileSync(path.join(process.cwd(), 'public', src), 'utf8')
    .replace(/\bid="([^"]+)"/g, `id="${prefix}-$1"`)
    .replace(/url\(#([^)]+)\)/g, `url(#${prefix}-$1)`);

  return (
    <figure className="not-prose my-8">
      <PlayOnView>
        <div
          aria-label={alt}
          className="[&>svg]:h-auto [&>svg]:w-full"
          // biome-ignore lint/security/noDangerouslySetInnerHtml: our own files from public/
          dangerouslySetInnerHTML={{ __html: svg }}
          role="img"
        />
      </PlayOnView>
    </figure>
  );
}
