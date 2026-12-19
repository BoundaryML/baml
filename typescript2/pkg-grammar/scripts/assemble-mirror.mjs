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

const distDir = resolve(pkgRoot, 'dist');
if (!existsSync(resolve(distDir, 'index.js'))) {
  console.error('dist/index.js missing; run `pnpm --filter @b/pkg-grammar build` first');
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
mkdirSync(resolve(out, 'grammars'), { recursive: true });
mkdirSync(resolve(out, '.github/workflows'), { recursive: true });

cpSync(distDir, resolve(out, 'dist'), { recursive: true });
cpSync(resolve(pkgRoot, 'baml.tmLanguage.json'), resolve(out, 'grammars/baml.tmLanguage.json'));
cpSync(resolve(pkgRoot, 'language-configuration.json'), resolve(out, 'language-configuration.json'));

cpSync(resolve(pkgRoot, 'baml.sublime-syntax'), resolve(out, 'grammars/baml.sublime-syntax'));
mkdirSync(resolve(out, 'syntaxes'), { recursive: true });
cpSync(resolve(pkgRoot, 'syntaxes/baml.xml'), resolve(out, 'syntaxes/baml.xml'));

mkdirSync(resolve(out, 'samples'), { recursive: true });
cpSync(
  resolve(pkgRoot, 'tests/fixtures/showcase__golden_sample.baml'),
  resolve(out, 'samples/baml.sample'),
);

cpSync(resolve(repoRoot, 'LICENSE'), resolve(out, 'LICENSE'));
cpSync(resolve(pkgRoot, 'mirror/README.md'), resolve(out, 'README.md'));
cpSync(resolve(pkgRoot, 'mirror/SUPPORT.md'), resolve(out, 'SUPPORT.md'));
cpSync(resolve(pkgRoot, 'mirror/publish.yml'), resolve(out, '.github/workflows/publish.yml'));

const pkg = JSON.parse(readFileSync(resolve(pkgRoot, 'mirror/package.json'), 'utf8'));
if (values.version) {
  pkg.version = values.version;
}
writeFileSync(resolve(out, 'package.json'), `${JSON.stringify(pkg, null, 2)}\n`);

console.log(`assembled mirror at ${out} (version ${pkg.version})`);
