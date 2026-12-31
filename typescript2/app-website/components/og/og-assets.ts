import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { GATE_LOGO } from '@/components/home/boundary-gate';

// Shared asset loaders for the Open Graph / link-preview image renderer.
//
// Fonts and images are read from disk relative to the project root.
// They live under `components/og/` (not `public/`, whose files are not bundled
// into serverless functions) and are force-included for the `/api/og` route
// via `outputFileTracingIncludes` in next.config so they survive on Vercel.
// Buffers are memoized per server instance.

export interface OgFont {
  name: string;
  data: Buffer;
  weight: 400 | 500;
  style: 'normal';
}

const OG_DIR = join(process.cwd(), 'components', 'og');

const read = (...segments: string[]) => readFileSync(join(OG_DIR, ...segments));

let fonts: OgFont[] | null = null;

export function ogFonts(): OgFont[] {
  if (!fonts) {
    fonts = [
      {
        data: read('fonts', 'Lexend-Medium.ttf'),
        name: 'Lexend',
        style: 'normal',
        weight: 500,
      },
      {
        data: read('fonts', 'Geist-Regular.ttf'),
        name: 'Geist',
        style: 'normal',
        weight: 400,
      },
    ];
  }
  return fonts;
}

const imgCache = new Map<string, string>();

function imageDataUri(file: string, mime = 'image/jpeg'): string {
  let uri = imgCache.get(file);
  if (!uri) {
    uri = `data:${mime};base64,${read(file).toString('base64')}`;
    imgCache.set(file, uri);
  }
  return uri;
}

export function podcastHosts(): { src: string; handle: string }[] {
  return [
    { handle: '@vaibcode', src: imageDataUri('host-vaibcode.jpg') },
    { handle: '@dexhorthy', src: imageDataUri('host-dexhorthy.jpg') },
  ];
}

export const LOGO_ASPECT = GATE_LOGO.width / GATE_LOGO.height;

export function boundaryLogo(): string {
  const paths = GATE_LOGO.paths.map((d) => `<path d="${d}"/>`).join('');
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${GATE_LOGO.viewBox}" fill="#FEFEFE">${paths}</svg>`;
  return `data:image/svg+xml;base64,${Buffer.from(svg).toString('base64')}`;
}

export function duskField(): string {
  return imageDataUri('dusk-field.jpg');
}

export function teamPhoto(): string {
  return imageDataUri('team.jpg');
}
