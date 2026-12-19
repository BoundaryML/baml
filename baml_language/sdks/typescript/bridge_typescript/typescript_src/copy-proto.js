import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));

const srcDir = path.join(__dirname, 'proto');
const destDir = path.join(__dirname, '..', 'dist', 'proto');

fs.mkdirSync(destDir, { recursive: true });
for (const f of ['baml_cffi.js', 'baml_cffi.d.ts']) {
    fs.copyFileSync(path.join(srcDir, f), path.join(destDir, f));
}
