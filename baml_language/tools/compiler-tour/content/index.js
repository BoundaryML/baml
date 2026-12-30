// The table of contents: modules in reading order.
import { orientation, frontend, mir } from "./part1.js";
import { linking, cranelift, runtime } from "./part2.js";
import { wasm, wider } from "./part3.js";

export const MODULES = [orientation, frontend, mir, linking, cranelift, runtime, wasm, wider];
