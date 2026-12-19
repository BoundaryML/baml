import { rmSync } from "node:fs";

rmSync(new URL("../dist/wasm/.gitignore", import.meta.url), { force: true });
rmSync(new URL("../dist/workerd-wasm/.gitignore", import.meta.url), { force: true });
