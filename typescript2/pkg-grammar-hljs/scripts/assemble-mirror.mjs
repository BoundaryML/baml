#!/usr/bin/env node

import { cpSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const here = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(here, '..');
const repoRoot = resolve(pkgRoot, '../..');

const { values } = parseArgs({
  options: {
    out: { type: 'string' },
    version: { type: 'string' },
  },
});

if (!values.out) {
  console.error('usage: assemble-mirror.mjs --out <dir> [--version <semver>]');
  process.exit(1);
}
if (values.version && !/^\d+\.\d+\.\d+$/.test(values.version)) {
  console.error(`invalid --version: ${values.version}`);
  process.exit(1);
}

const out = resolve(process.cwd(), values.out);

const canonical = (path) => {
  let existing = path;
  let remainder = '';
  while (!existsSync(existing)) {
    remainder = join(basename(existing), remainder);
    existing = dirname(existing);
  }
  return join(realpathSync(existing), remainder);
};
const overlaps = (a, b) => {
  const rel = relative(a, b);
  return rel === '' || (rel !== '..' && !rel.startsWith(`..${sep}`) && !isAbsolute(rel));
};
const realOut = canonical(out);
const realRepo = canonical(repoRoot);
if (overlaps(realRepo, realOut) || overlaps(realOut, realRepo)) {
  console.error(`--out must not overlap the repository: ${out}`);
  process.exit(1);
}
rmSync(out, { recursive: true, force: true });
mkdirSync(resolve(out, '.github/workflows'), { recursive: true });

cpSync(resolve(pkgRoot, 'src'), resolve(out, 'src'), { recursive: true });

const esm = readFileSync(resolve(pkgRoot, 'src/baml.js'), 'utf8');
if (!/^export default function baml\(/m.test(esm)) {
  console.error('src/baml.js no longer `export default function baml(...)`; fix the dist wrapper');
  process.exit(1);
}
const iife = `// Generated from src/baml.js by assemble-mirror.mjs. Do not edit.
// Browser/CDN build: load after highlight.js and the language self-registers.
// Node/bundler consumers should import the package's ESM export instead.
(function () {
  ${esm.replace('export default function', 'function').trimEnd().split('\n').join('\n  ')}
  if (typeof globalThis !== 'undefined' && globalThis.hljs) {
    globalThis.hljs.registerLanguage('baml', baml);
  }
})();
`;
mkdirSync(resolve(out, 'dist'), { recursive: true });
writeFileSync(resolve(out, 'dist/baml.js'), iife);

cpSync(resolve(repoRoot, 'LICENSE'), resolve(out, 'LICENSE'));
cpSync(resolve(pkgRoot, 'mirror/README.md'), resolve(out, 'README.md'));
cpSync(resolve(pkgRoot, 'mirror/publish.yml'), resolve(out, '.github/workflows/publish.yml'));

const pkg = JSON.parse(readFileSync(resolve(pkgRoot, 'mirror/package.json'), 'utf8'));
if (values.version) {
  pkg.version = values.version;
}
writeFileSync(resolve(out, 'package.json'), `${JSON.stringify(pkg, null, 2)}\n`);

console.log(`assembled mirror at ${out} (version ${pkg.version})`);
