'use client';

import { useId, useState } from 'react';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';

export function MDXTerm({
  children,
  def,
}: {
  children: React.ReactNode;
  def: string;
}) {
  const [open, setOpen] = useState(false);
  const defId = useId();
  return (
    <Popover onOpenChange={setOpen} open={open}>
      <PopoverTrigger asChild>
        <button
          aria-describedby={defId}
          className="cursor-help bg-transparent p-0 text-inherit underline decoration-current/50 decoration-dotted underline-offset-[0.2em] [font:inherit] focus-visible:outline focus-visible:outline-1 focus-visible:outline-offset-2"
          onBlur={() => setOpen(false)}
          onClick={(event) => {
            event.preventDefault();
            setOpen(true);
          }}
          onFocus={() => setOpen(true)}
          onMouseEnter={() => setOpen(true)}
          onMouseLeave={() => setOpen(false)}
          type="button"
        >
          {children}
        </button>
      </PopoverTrigger>
      <span className="sr-only" id={defId}>
        {def}
      </span>
      <PopoverContent
        aria-hidden
        className="w-auto max-w-80 border-[var(--rule)] bg-[var(--raised)] px-4 py-3 text-[14px] leading-[22px] text-[var(--ink-2)]"
        onCloseAutoFocus={(event) => event.preventDefault()}
        onOpenAutoFocus={(event) => event.preventDefault()}
        side="top"
      >
        {def}
      </PopoverContent>
    </Popover>
  );
}
