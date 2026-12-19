import { getWasmPanicRegistry } from './panic';

let installed = false;
let panicCallback: ((message: string) => void) | null = null;

export function onWasmPanic(callback: (message: string) => void): void {
  panicCallback = callback;
}

export function installWasmPanicHook(): void {
  if (installed) return;
  installed = true;

  const originalConsoleError = console.error;
  const registry = getWasmPanicRegistry();

  console.error = (...args: unknown[]) => {
    const firstArg = args[0];
    if (typeof firstArg === 'string') {
      if (
        firstArg.includes('panicked at') ||
        firstArg.includes('wasm-bindgen')
      ) {
        const message = args.map((a) => String(a)).join(' ');
        registry.set_message(message);
        if (panicCallback) {
          panicCallback(message);
        }
      }
    }

    originalConsoleError.apply(console, args);
  };
}
