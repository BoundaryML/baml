import type { ReactNode } from 'react';

export const LINKS = {
  boundary: 'https://boundaryml.com',
  demos: 'https://github.com/boundaryml/baml-demos',
  discord: 'https://discord.gg/yzaTpQ3tdT',
  explore: '/#features-title',
  github: 'https://github.com/boundaryml/baml',
  quickstart: '/quickstart',
  youtube: 'https://www.youtube.com/@boundaryml',
} as const;

export const WRAP = 'w-full max-w-[1440px] mx-auto px-(--frame-pad)';

export const PAD_Y = 'py-16 md:py-24 lg:py-32';
export const LANES = 'flex flex-col lg:flex-row gap-7 md:gap-10 lg:gap-24';
export const LEFT = 'lg:w-[528px] shrink-0';

export function Arrow() {
  return (
    <span
      aria-hidden
      className="inline-block transition-transform duration-200 group-hover:-translate-y-0.5 group-hover:translate-x-0.5"
    >
      ↗
    </span>
  );
}

type Variant = 'primary' | 'secondary' | 'onPainting';

const VARIANTS: Record<Variant, string> = {
  onPainting: 'border border-white/40 text-white hover:border-white',
  primary: 'bg-accent text-on-accent hover:bg-accent-hover',
  secondary: 'border border-accent/35 text-accent hover:border-accent/70',
};

export function Button({
  href,
  variant = 'primary',
  children,
}: {
  href: string;
  variant?: Variant;
  children: ReactNode;
}) {
  return (
    <a
      className={`inline-flex items-center px-5 h-[46px] rounded-lg text-[15px] font-medium active:translate-y-px transition ${VARIANTS[variant]}`}
      href={href}
      {...(href.startsWith('http')
        ? { rel: 'noopener', target: '_blank' }
        : {})}
    >
      {children}
    </a>
  );
}

export const K = ({ children }: { children: ReactNode }) => (
  <span className="text-clover">{children}</span>
);
export const T = ({ children }: { children: ReactNode }) => (
  <span className="text-white">{children}</span>
);
export const S = ({ children }: { children: ReactNode }) => (
  <span className="text-periwinkle">{children}</span>
);
export const C = ({ children }: { children: ReactNode }) => (
  <span className="text-muted">{children}</span>
);

export function Cmd({ children }: { children: ReactNode }) {
  return <code className="font-mono text-[0.94em] text-ink-2">{children}</code>;
}
