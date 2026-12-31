'use client';

import {
  type ReactNode,
  type RefObject,
  useEffect,
  useRef,
  useState,
} from 'react';

export function Hyper({
  children = 'hyperobservability',
}: {
  children?: string;
}) {
  const pixel = /^hyperobserv/i.test(children);
  return (
    <span className={`${pixel ? 'hyper ' : ''}text-clover`}>{children}</span>
  );
}

export function leftVertically(e: { clientY: number; currentTarget: Element }) {
  const r = e.currentTarget.getBoundingClientRect();
  return e.clientY <= r.top + 1 || e.clientY >= r.bottom - 1;
}

export const sweep = (p: number) => Math.min(1, Math.max(0, (p - 0.04) / 0.9));

const ease = (k: number) => (k < 0.5 ? 2 * k * k : 1 - (-2 * k + 2) ** 2 / 2);

export function useReducedMotion() {
  const [reduce, setReduce] = useState(false);
  useEffect(() => {
    const query = window.matchMedia('(prefers-reduced-motion: reduce)');
    const update = () => setReduce(query.matches);
    update();
    query.addEventListener('change', update);
    return () => query.removeEventListener('change', update);
  }, []);
  return reduce;
}

export function useInView(ref: RefObject<HTMLElement | null>, line = 0.75) {
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || seen) return;
    let io: IntersectionObserver | undefined;
    // The margin is in pixels of the window's height: browsers have disagreed on what a percentage
    // margin is relative to. A resize before the figure is seen moves the line with the window.
    const watch = () => {
      io?.disconnect();
      io = new IntersectionObserver(
        ([entry]) => {
          if (entry.isIntersecting) {
            setSeen(true);
            io?.disconnect();
          }
        },
        {
          rootMargin: `0px 0px -${Math.round((1 - line) * window.innerHeight)}px 0px`,
        },
      );
      io.observe(el);
    };
    watch();
    window.addEventListener('resize', watch);
    return () => {
      window.removeEventListener('resize', watch);
      io?.disconnect();
    };
  }, [ref, line, seen]);
  return seen;
}

export function useVisible(ref: RefObject<HTMLElement | null>) {
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const io = new IntersectionObserver(
      ([entry]) => setVisible(entry.isIntersecting),
      { rootMargin: '0px 0px -25% 0px' },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [ref]);
  return visible;
}

export function useTween(
  target: number,
  ms: number,
  snap = false,
  linear = false,
) {
  const reduce = useReducedMotion();
  const [value, setValue] = useState(target);
  const current = useRef(target);
  useEffect(() => {
    const from = current.current;
    if (from === target) return;
    if (reduce || snap) {
      current.current = target;
      setValue(target);
      return;
    }
    const start = performance.now();
    let frame = 0;
    const tick = (now: number) => {
      const k = Math.min(1, (now - start) / ms);
      current.current = from + (target - from) * (linear ? k : ease(k));
      setValue(current.current);
      if (k < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [target, ms, reduce, snap, linear]);
  return value;
}

export function Played({
  children,
  line,
  linear = false,
  ms = 2400,
}: {
  children: (p: number) => ReactNode;
  line?: number;
  linear?: boolean;
  ms?: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const seen = useInView(ref, line);
  const reduce = useReducedMotion();
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (seen || reduce) setDone(true);
  }, [seen, reduce]);
  const p = useTween(done || seen || reduce ? 1 : 0, ms, false, linear);
  return <div ref={ref}>{children(p)}</div>;
}

export function Scrubbed({
  children,
  from = 0.9,
  to = 0.3,
}: {
  children: (p: number) => ReactNode;
  from?: number;
  to?: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const reduce = useReducedMotion();
  const [p, setP] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el || reduce) return;
    let frame = 0;
    let shown = -1;
    const target = () => {
      const r = el.getBoundingClientRect();
      const vh = window.innerHeight;
      const mid = r.top + r.height / 2;
      return Math.min(1, Math.max(0, (vh * from - mid) / (vh * (from - to))));
    };
    const tick = () => {
      frame = 0;
      const t = target();
      shown = shown < 0 ? t : shown + (t - shown) * 0.18;
      if (Math.abs(t - shown) < 0.0005) shown = t;
      setP(shown);
      if (shown !== t) frame = requestAnimationFrame(tick);
    };
    const wake = () => {
      if (!frame) frame = requestAnimationFrame(tick);
    };
    wake();
    window.addEventListener('scroll', wake, { passive: true });
    window.addEventListener('resize', wake);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener('scroll', wake);
      window.removeEventListener('resize', wake);
    };
  }, [from, to, reduce]);
  return <div ref={ref}>{children(reduce ? 1 : p)}</div>;
}

const PICK_MS = 320;

export function Looped({
  children,
  hold = 2800,
  move = 1800,
}: {
  children: (
    p: number,
    pick: (end: 0 | 1) => void,
    wait: number | null,
  ) => ReactNode;
  hold?: number;
  move?: number;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const reduce = useReducedMotion();
  const [p, setP] = useState(0);
  const [wait, setWait] = useState<number | null>(0);
  const [tallest, setTallest] = useState(0);
  const [still, setStill] = useState<0 | 1>(1);
  const picked = useRef<0 | 1 | null>(null);
  const resume = useRef<0 | 1 | null>(null);
  const shown = useRef(0);

  useEffect(() => {
    const el = ref.current?.firstElementChild;
    if (!el) return;
    const height = () => el.getBoundingClientRect().height;
    const watcher = new ResizeObserver(() =>
      setTallest((h) => (height() === 0 ? 0 : Math.max(h, height()))),
    );
    watcher.observe(el);
    let width = innerWidth;
    const resized = () => {
      if (innerWidth === width) return;
      width = innerWidth;
      setTallest(height());
    };
    addEventListener('resize', resized);
    return () => {
      watcher.disconnect();
      removeEventListener('resize', resized);
    };
  }, []);

  useEffect(() => {
    const el = ref.current;
    if (!el || reduce) return;
    const sweepMs = hold + move;
    const lap = 2 * sweepMs;
    const half = move / sweepMs / 2;
    let clock = 0;
    let marker = 0;
    let last = performance.now();
    let frame = 0;
    const tick = (now: number) => {
      const target = picked.current;
      if (target !== null) {
        const step = (now - last) / PICK_MS;
        const d = target - shown.current;
        shown.current += Math.sign(d) * Math.min(Math.abs(d), step);
      } else {
        if (resume.current !== null) {
          clock = resume.current === 1 ? sweepMs : 0;
          resume.current = null;
        }
        clock = (clock + now - last) % lap;
        const there = clock < sweepMs ? clock / sweepMs : 2 - clock / sweepMs;
        marker = 0.5 - 0.5 * Math.cos(Math.PI * there);
        shown.current = ease(
          Math.min(1, Math.max(0, (marker - (0.5 - half)) / (2 * half))),
        );
      }
      last = now;
      setP(shown.current);
      setWait(target !== null ? null : marker);
      frame = requestAnimationFrame(tick);
    };
    const io = new IntersectionObserver(([entry]) => {
      if (entry.isIntersecting) {
        if (!frame) {
          last = performance.now();
          frame = requestAnimationFrame(tick);
        }
      } else {
        cancelAnimationFrame(frame);
        frame = 0;
        if (picked.current !== null) {
          resume.current = picked.current;
          picked.current = null;
        }
      }
    });
    io.observe(el);
    return () => {
      cancelAnimationFrame(frame);
      io.disconnect();
    };
  }, [hold, move, reduce]);

  return (
    <div
      onPointerLeave={(e) => {
        if (
          e.pointerType === 'mouse' &&
          picked.current !== null &&
          leftVertically(e)
        ) {
          resume.current = picked.current;
          picked.current = null;
        }
      }}
      ref={ref}
      style={{ minHeight: tallest || undefined }}
    >
      {children(
        reduce ? still : p,
        (end) => {
          if (reduce) setStill(end);
          else picked.current = end;
        },
        reduce ? null : wait,
      )}
    </div>
  );
}
