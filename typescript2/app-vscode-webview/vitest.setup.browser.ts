import '@testing-library/jest-dom/vitest';
import { beforeAll } from 'vitest';

beforeAll(async () => {
  const initWasm = (await import('@b/bridge_wasm')).default;
  await initWasm();
});
