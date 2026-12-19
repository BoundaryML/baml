import { createContext, useContext, useSyncExternalStore } from 'react';

export type GraphTheme = 'light' | 'dark';

function parseRgb(value: string): [number, number, number, number] | null {
  const m = value.match(
    /rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)(?:[\s,/]+([\d.]+))?/i,
  );
  if (!m) return null;
  return [
    Number(m[1]),
    Number(m[2]),
    Number(m[3]),
    m[4] === undefined ? 1 : Number(m[4]),
  ];
}

function luminance([r, g, b]: [number, number, number]): number {
  return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255;
}

export function resolveGraphTheme(): GraphTheme {
  if (typeof document === 'undefined' || !document.body) return 'light';

  const kind = document.body.dataset?.vscodeThemeKind;
  if (kind) return kind.includes('light') ? 'light' : 'dark';

  try {
    const probe = document.createElement('div');
    probe.style.cssText =
      'position:absolute;width:0;height:0;visibility:hidden;background:var(--background, var(--vscode-editor-background, #1f1f1f))';
    document.body.appendChild(probe);
    const bg = getComputedStyle(probe).backgroundColor;
    probe.remove();
    const rgb = parseRgb(bg);
    if (rgb && rgb[3] !== 0) {
      return luminance([rgb[0], rgb[1], rgb[2]]) < 0.5 ? 'dark' : 'light';
    }
  } catch {
  }

  if (
    typeof window !== 'undefined' &&
    window.matchMedia?.('(prefers-color-scheme: dark)').matches
  ) {
    return 'dark';
  }
  return 'light';
}

let cached: GraphTheme | null = null;

function recompute(): void {
  cached = resolveGraphTheme();
}

function getSnapshot(): GraphTheme {
  if (cached === null) recompute();
  return cached as GraphTheme;
}

function subscribe(onChange: () => void): () => void {
  const notify = () => {
    const prev = cached;
    recompute();
    if (cached !== prev) onChange();
  };

  const cleanups: Array<() => void> = [];

  if (typeof document !== 'undefined') {
    const observer = new MutationObserver(notify);
    observer.observe(document.body, {
      attributes: true,
      attributeFilter: ['data-vscode-theme-kind', 'class', 'style'],
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['class', 'style'],
    });
    cleanups.push(() => observer.disconnect());
  }

  if (typeof window !== 'undefined' && window.matchMedia) {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    mq.addEventListener('change', notify);
    cleanups.push(() => mq.removeEventListener('change', notify));
  }

  return () => cleanups.forEach((fn) => fn());
}

export function useGraphTheme(): GraphTheme {
  return useSyncExternalStore(subscribe, getSnapshot, () => 'light');
}

export const GraphThemeContext = createContext<GraphTheme>('light');

export function useGraphThemeContext(): GraphTheme {
  return useContext(GraphThemeContext);
}
