'use client';

import {
  type RefObject,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';

const NAV_CLEARANCE = 88;
const EASE = 0.18;

const clamp = (v: number) => Math.min(1, Math.max(0, v));

function measure(
  track: HTMLElement,
  pin: HTMLElement,
  follow: HTMLElement,
): number {
  const vh = window.innerHeight;
  const h = pin.offsetHeight;
  if (getComputedStyle(pin).position === 'sticky') {
    // Center the pinned block in the space under the nav. Only a sticky block gets a top: on a
    // relatively placed one it would shift the block.
    pin.style.top = `${Math.max(NAV_CLEARANCE, (vh - h) / 2 + NAV_CLEARANCE / 2)}px`;
    const r = track.getBoundingClientRect();
    const range = r.height - h;
    if (range <= 0) return 1;
    return clamp((Number.parseFloat(pin.style.top) - r.top) / range);
  }
  const top = follow.getBoundingClientRect().top;
  return clamp((vh * 0.9 - top) / (vh * 0.65));
}

export function useScrollProgress(
  track: RefObject<HTMLElement | null>,
  pin: RefObject<HTMLElement | null>,
  follow?: RefObject<HTMLElement | null>,
) {
  const [progress, setProgress] = useState<number | null>(null);
  const [still, setStill] = useState(false);
  const snap = useRef(false);

  useLayoutEffect(() => {
    const t = track.current;
    const p = pin.current;
    const f = follow?.current ?? p;
    if (!t || !p || !f) return;
    const reduce = window.matchMedia('(prefers-reduced-motion: reduce)');
    let frame = 0;
    let shown = measure(t, p, f);
    let visible = false;

    const tick = () => {
      frame = 0;
      setStill(reduce.matches);
      if (reduce.matches) {
        setProgress(1);
        return;
      }
      const target = measure(t, p, f);
      shown = snap.current ? target : shown + (target - shown) * EASE;
      snap.current = false;
      if (Math.abs(target - shown) < 0.0005) shown = target;
      setProgress(shown);
      if (visible && shown !== target) frame = requestAnimationFrame(tick);
    };
    const wake = () => {
      if (!frame) frame = requestAnimationFrame(tick);
    };

    setStill(reduce.matches);
    setProgress(reduce.matches ? 1 : shown);
    const observer = new IntersectionObserver(
      ([entry]) => {
        visible = entry.isIntersecting;
        if (visible) wake();
      },
      { rootMargin: '50% 0px' },
    );
    observer.observe(t);
    window.addEventListener('scroll', wake, { passive: true });
    window.addEventListener('resize', wake);
    reduce.addEventListener('change', wake);
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.removeEventListener('scroll', wake);
      window.removeEventListener('resize', wake);
      reduce.removeEventListener('change', wake);
    };
  }, [track, pin, follow]);

  const scrollTo = useCallback(
    (to: number) => {
      const t = track.current;
      const p = pin.current;
      if (!t || !p) return;
      const r = t.getBoundingClientRect();
      const top = Number.parseFloat(p.style.top) || NAV_CLEARANCE;
      const y = window.scrollY + r.top - top + to * (r.height - p.offsetHeight);
      snap.current = true;
      window.scrollTo({ behavior: 'instant', top: y });
    },
    [track, pin],
  );

  return [progress, scrollTo, still] as const;
}

export function ramp(p: number, from: number, to: number) {
  const x = clamp((p - from) / (to - from));
  return x * x * (3 - 2 * x);
}
