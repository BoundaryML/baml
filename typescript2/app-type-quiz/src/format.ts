import init, { format } from '@quiz/fmt';

let started: Promise<unknown> | undefined;

export function loadFormatter(): Promise<unknown> {
  const already = started;
  if (already !== undefined) {
    return already;
  }
  const starting = init();
  started = starting;
  return starting;
}

export function formatSource(source: string): string {
  try {
    return format(source);
  } catch (error) {
    console.error('the formatter failed on a generated case', error);
    return source;
  }
}
