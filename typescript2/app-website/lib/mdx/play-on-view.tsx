'use client';

import { type ReactNode, useEffect, useRef } from 'react';

/** Sets `data-play` on its wrapper once it is mostly in view, so CSS animations keyed
 *  on `[data-play]` start when the reader can see them. */
export function PlayOnView({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        // `isIntersecting` is true at any visible fraction (and on the initial
        // observation), so wait for the threshold itself.
        if (!entry || entry.intersectionRatio < 0.6) return;
        el.dataset.play = '';
        observer.disconnect();
      },
      { threshold: 0.6 },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  return <div ref={ref}>{children}</div>;
}
