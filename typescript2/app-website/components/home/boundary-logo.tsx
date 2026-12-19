import { ALT_LOGO, ALT_MARK } from '@/components/home/boundary-alt';
import { GATE_LOGO, GATE_MARK } from '@/components/home/boundary-gate';
import { LAMB_PATHS } from '@/components/home/lamb';

const ALT_MARK_HEIGHT = 144;

export function BoundaryMark({ className }: { className?: string }) {
  return (
    // biome-ignore lint/a11y/noSvgWithoutTitle: decorative, the text beside it names it
    <svg
      aria-hidden
      className={className}
      fill="currentColor"
      viewBox={GATE_MARK.viewBox}
    >
      {GATE_MARK.paths.map((d) => (
        <path d={d} key={d} />
      ))}
    </svg>
  );
}

export function BoundaryLogo({ className }: { className?: string }) {
  return (
    <svg
      aria-label="Boundary"
      className={className}
      fill="currentColor"
      role="img"
      viewBox={GATE_LOGO.viewBox}
    >
      {GATE_LOGO.paths.map((d) => (
        <path d={d} key={d} />
      ))}
    </svg>
  );
}

export const LAMB_MARK = {
  height: ALT_MARK_HEIGHT + 32,
  lambScale: 0.24,
  lift: 32,
  piece: ALT_LOGO.paths[2],
  width: 86,
} as const;

function LambMarkParts() {
  return (
    <>
      <g
        transform={`translate(0 ${-LAMB_MARK.lift}) scale(${LAMB_MARK.lambScale})`}
      >
        {LAMB_PATHS.map((d) => (
          <path d={d} key={d} />
        ))}
      </g>
      <path d={LAMB_MARK.piece} />
    </>
  );
}

export function BoundaryLambMark({ className }: { className?: string }) {
  return (
    // biome-ignore lint/a11y/noSvgWithoutTitle: decorative, the text beside it names it
    <svg
      aria-hidden
      className={className}
      fill="currentColor"
      viewBox={`0 ${-LAMB_MARK.lift} ${LAMB_MARK.width} ${LAMB_MARK.height}`}
    >
      <LambMarkParts />
    </svg>
  );
}

export function BoundaryLambLogo({ className }: { className?: string }) {
  return (
    <svg
      aria-label="Boundary"
      className={className}
      fill="currentColor"
      role="img"
      viewBox={`0 ${-LAMB_MARK.lift} ${ALT_LOGO.width} ${LAMB_MARK.height}`}
    >
      <LambMarkParts />
      {ALT_LOGO.paths.slice(ALT_MARK.paths.length).map((d) => (
        <path d={d} key={d} />
      ))}
    </svg>
  );
}
