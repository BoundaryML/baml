import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const packageRoot = path.join(__dirname, '..');
const distDir = path.join(packageRoot, 'dist');

if (!fs.existsSync(distDir)) {
  console.error('dist/ is missing; run `pnpm build:debug` first.');
  process.exit(1);
}

const attwDir = path.join(packageRoot, 'node_modules', '@arethetypeswrong', 'cli');
const attwManifest = JSON.parse(fs.readFileSync(path.join(attwDir, 'package.json'), 'utf8'));
const attwBin = attwManifest.bin;
const attwEntry = path.resolve(attwDir, typeof attwBin === 'string' ? attwBin : attwBin.attw);

const stagingDir = fs.mkdtempSync(path.join(os.tmpdir(), 'baml-bridge-attw-'));
try {
  fs.cpSync(distDir, path.join(stagingDir, 'dist'), {
    recursive: true,
    filter: (source) => !source.endsWith('.node'),
  });
  fs.copyFileSync(path.join(packageRoot, 'package.json'), path.join(stagingDir, 'package.json'));

  const result = spawnSync(
    process.execPath,
    [attwEntry, '--pack', '--profile', 'esm-only', ...process.argv.slice(2)],
    { cwd: stagingDir, stdio: 'inherit' },
  );
  if (result.error) {
    throw result.error;
  }
  process.exitCode = result.status ?? 1;
} finally {
  fs.rmSync(stagingDir, { recursive: true, force: true });
}
