'use client';

import { Highlight } from '@/components/home/code';

export interface LiveCodeProps {
  code: string;
  filename: string;
  maxHeight?: number;
  runnable?: boolean;
}

/** Static highlighted BAML code block. */
export function LiveCode({ code, filename, maxHeight = 900 }: LiveCodeProps) {
  const source = code.trimEnd();
  return (
    <div className="not-prose my-7">
      <div className="overflow-hidden rounded-xl border border-rule bg-[#121212]">
        <div className="flex h-10 items-center border-b border-rule pl-4">
          <span className="font-mono text-[12px] text-body">{filename}</span>
        </div>
        <pre
          className="overflow-x-auto px-4 py-3 font-mono text-[13px] leading-5 text-[#BDBDC4]"
          style={{ maxHeight }}
        >
          {source.split('\n').map((line, i) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: a sample's lines keep their positions
            <div className="whitespace-pre-wrap" key={i}>
              {line ? <Highlight line={line} /> : ' '}
            </div>
          ))}
        </pre>
      </div>
    </div>
  );
}
