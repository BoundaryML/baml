import type { FC } from 'react';
import { useEffect, useRef, useState } from 'react';

import type { RunOutputChunk } from './run-store-projections';

import '@xterm/xterm/css/xterm.css';

const FONT_SIZE = 12;
const LINE_HEIGHT = 1.4;
const ROW_PX = Math.ceil(FONT_SIZE * LINE_HEIGHT);
const MIN_ROWS = 3;
const MAX_ROWS = 24;

type TerminalHandle = {
  write: (data: string, callback?: () => void) => void;
  reset: () => void;
  dispose: () => void;
  buffer: { active: { length: number } };
};

export type RunOutputTerminalProps = {
  chunks: RunOutputChunk[];
  runKey: string | null;
};

export const RunOutputTerminal: FC<RunOutputTerminalProps> = ({ chunks, runKey }) => {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const termRef = useRef<TerminalHandle | null>(null);
  const fitRef = useRef<{ fit: () => void } | null>(null);
  const writtenRef = useRef(0);
  const pendingRef = useRef<string[]>([]);
  const [rows, setRows] = useState(MIN_ROWS);

  useEffect(() => {
    let disposed = false;
    const host = hostRef.current;
    if (!host) return;

    void (async () => {
      const [{ Terminal }, { FitAddon }] = await Promise.all([
        import('@xterm/xterm'),
        import('@xterm/addon-fit'),
      ]);
      if (disposed) return;

      const term = new Terminal({
        convertEol: true,
        cursorBlink: false,
        cursorStyle: 'bar',
        disableStdin: true,
        fontSize: FONT_SIZE,
        lineHeight: LINE_HEIGHT,
        fontFamily:
          'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace',
        scrollback: 10_000,
        theme: { background: '#00000000' },
        allowTransparency: true,
      });
      const fit = new FitAddon();
      term.loadAddon(fit);
      term.open(host);
      fit.fit();

      termRef.current = term as unknown as TerminalHandle;
      fitRef.current = fit;
      for (const text of pendingRef.current) term.write(text);
      pendingRef.current = [];
    })();

    return () => {
      disposed = true;
      termRef.current?.dispose();
      termRef.current = null;
      fitRef.current = null;
      writtenRef.current = 0;
      pendingRef.current = [];
    };
  }, []);

  useEffect(() => {
    const host = hostRef.current;
    if (!host || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => fitRef.current?.fit());
    observer.observe(host);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    termRef.current?.reset();
    writtenRef.current = 0;
    pendingRef.current = [];
    setRows(MIN_ROWS);
  }, [runKey]);

  useEffect(() => {
    if (chunks.length < writtenRef.current) {
      termRef.current?.reset();
      writtenRef.current = 0;
      pendingRef.current = [];
    }
    const first = writtenRef.current;
    for (let i = first; i < chunks.length; i++) {
      const text = chunks[i]!.text;
      if (termRef.current) {
        const isLast = i === chunks.length - 1;
        termRef.current.write(
          text,
          isLast
            ? () => {
                const used = termRef.current?.buffer.active.length;
                if (used == null) return;
                const next = Math.min(MAX_ROWS, Math.max(MIN_ROWS, used));
                setRows((prev) => (prev === next ? prev : next));
              }
            : undefined,
        );
      } else {
        pendingRef.current.push(text);
      }
    }
    writtenRef.current = chunks.length;
  }, [chunks]);

  return (
    <div
      ref={hostRef}
      className="w-full overflow-hidden"
      style={{ height: rows * ROW_PX }}
    />
  );
};
