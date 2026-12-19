'use client';

import dynamic from 'next/dynamic';
import { useCallback, useState } from 'react';
import { Highlight } from '@/components/home/code';
import type { BamlEditorProps } from './baml-editor';

const BamlEditor = dynamic(() => import('./baml-editor'), { ssr: false });

const heightOf = (code: string, max: number) =>
  Math.min(max, code.split('\n').length * 20 + 24);

export function LiveCode({
  code,
  filename,
  runnable = true,
  maxHeight = 900,
}: Omit<BamlEditorProps, 'awake'>) {
  const [near, setNear] = useState(false);
  const [seen, setSeen] = useState(false);
  const watch = useCallback((node: HTMLDivElement | null) => {
    if (!node) return undefined;
    const margin = Math.round(window.innerHeight * 1.5);
    const observer = new IntersectionObserver(
      ([entry]) => {
        setNear(entry.isIntersecting);
        if (entry.isIntersecting) setSeen(true);
      },
      { rootMargin: `${margin}px 0px` },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  const source = code.trimEnd();
  return (
    <div className="not-prose my-7" ref={watch}>
      {seen ? (
        <BamlEditor
          awake={near}
          code={source}
          filename={filename}
          maxHeight={maxHeight}
          runnable={runnable}
        />
      ) : (
        <div className="overflow-hidden rounded-xl border border-rule bg-[#121212]">
          <div className="flex h-10 items-center border-b border-rule pl-4">
            <span className="font-mono text-[12px] text-body">{filename}</span>
          </div>
          <pre
            className="overflow-hidden px-4 py-3 font-mono text-[13px] leading-5 text-[#BDBDC4]"
            style={{ height: heightOf(source, maxHeight) }}
          >
            {source.split('\n').map((line, i) => (
              // biome-ignore lint/suspicious/noArrayIndexKey: a sample's lines keep their positions
              <div className="whitespace-pre-wrap" key={i}>
                {line ? <Highlight line={line} /> : ' '}
              </div>
            ))}
          </pre>
        </div>
      )}
    </div>
  );
}
