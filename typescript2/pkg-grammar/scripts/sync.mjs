#!/usr/bin/env node

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(here, '..');
const extRoot = resolve(pkgRoot, '../app-vscode-ext');

const MIRRORED = [
  ['baml.tmLanguage.json', 'syntaxes/baml.tmLanguage.json'],
  ['language-configuration.json', 'language-configuration.json'],
];

const check = process.argv.includes('--check');
let drifted = false;

for (const [name, mirrorRel] of MIRRORED) {
  const canonical = readFileSync(resolve(pkgRoot, name), 'utf8');
  const mirrorPath = resolve(extRoot, mirrorRel);

  if (check) {
    let mirror = null;
    try {
      mirror = readFileSync(mirrorPath, 'utf8');
    } catch {
    }
    if (mirror !== canonical) {
      drifted = true;
      console.error(`✗ ${name}: app-vscode-ext/${mirrorRel} is out of sync with @b/pkg-grammar`);
    }
  } else {
    writeFileSync(mirrorPath, canonical);
    console.log(`✓ synced ${name} → app-vscode-ext/${mirrorRel}`);
  }
}

if (check && drifted) {
  console.error('\nThese files live in typescript2/pkg-grammar. Run:\n  pnpm --filter @b/pkg-grammar sync\nthen commit the regenerated copies in app-vscode-ext.');
  process.exit(1);
}
