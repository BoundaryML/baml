import { type ReactNode, useId } from 'react';

type Bar = {
  label: string;
  sublabel?: string;
  value: number;
  /** Draws the bar hatched in light purple. */
  highlight?: boolean;
};

type Arrow = { from: number; to: number; label?: string };

const W = 760;
const BAR_W = 120;
const PLOT_H = 200;
const TOP = 70; // room for the title and the tallest bar's value
const BASE = TOP + PLOT_H;
const H = BASE + 70;
const PURPLE = 'var(--color-clover-300, #caaaf2)';

/** Bar chart for blog posts. `unit` is appended to each value (e.g. " s");
 *  Each of `arrows` connects two bars, given by index, with an optional label.
 *  `caption` is shown under the chart. */
export function BarChart({
  arrows = [],
  bars,
  caption,
  title,
  unit = '',
}: {
  arrows?: Arrow[];
  bars: Bar[];
  caption?: ReactNode;
  title: string;
  unit?: string;
}) {
  const hatch = useId();
  const head = useId();
  const max = Math.max(...bars.map((b) => b.value));
  const slot = W / bars.length;
  const cx = (i: number) => slot * i + slot / 2;
  const h = (v: number) => (v / max) * PLOT_H;
  const fmt = (v: number) => `${v.toLocaleString('en')}${unit}`;
  const top = (i: number) => BASE - h(bars[i]?.value ?? 0);
  // ponytail: a straight line from beside one bar's top to above the other's;
  // fine for a few arrows, overlapping arrows would need routing.
  const line = ({ from, to }: Arrow) => {
    const dir = Math.sign(to - from);
    const x1 = cx(from) + dir * (BAR_W / 2 + 16);
    const y1 = top(from) + 10;
    const x2 = cx(to) - dir * (BAR_W / 2 + 20);
    const y2 = top(to) - 30;
    // Keep the label upright when the arrow points left.
    let angle = (Math.atan2(y2 - y1, x2 - x1) * 180) / Math.PI;
    if (Math.abs(angle) > 90) angle += 180;
    return { angle, x1, x2, y1, y2 };
  };

  return (
    <figure className="not-prose my-8">
      <svg
        aria-label={`${title}: ${bars
          .map(
            (b) =>
              `${b.label}${b.sublabel ? ` ${b.sublabel}` : ''} ${fmt(b.value)}`,
          )
          .join(', ')}`}
        className="w-full font-mono text-ink"
        role="img"
        viewBox={`0 0 ${W} ${H}`}
        xmlns="http://www.w3.org/2000/svg"
      >
        <defs>
          <pattern
            height="8"
            id={hatch}
            patternTransform="rotate(45)"
            patternUnits="userSpaceOnUse"
            width="8"
          >
            <rect fill={PURPLE} fillOpacity={0.15} height="8" width="8" />
            <line stroke={PURPLE} strokeWidth={2} x1="0" x2="0" y1="0" y2="8" />
          </pattern>
          <marker
            id={head}
            markerHeight="7"
            markerWidth="7"
            orient="auto"
            refX="9"
            refY="5"
            viewBox="0 0 10 10"
          >
            <path d="M1 1 9 5 1 9" fill="none" stroke="currentColor" />
          </marker>
        </defs>
        <text
          fill="currentColor"
          fontSize={17}
          textAnchor="middle"
          x={W / 2}
          y={30}
        >
          {title}
        </text>
        {bars.map((b, i) => (
          <g key={b.label + (b.sublabel ?? '')}>
            <rect
              fill={b.highlight ? `url(#${hatch})` : 'none'}
              height={h(b.value)}
              stroke={b.highlight ? PURPLE : 'currentColor'}
              strokeWidth={b.highlight ? 1.75 : 1.25}
              width={BAR_W}
              x={cx(i) - BAR_W / 2}
              y={BASE - h(b.value)}
            />
            <text
              fill={b.highlight ? PURPLE : 'currentColor'}
              fontSize={15}
              textAnchor="middle"
              x={cx(i)}
              y={BASE - h(b.value) - 10}
            >
              {fmt(b.value)}
            </text>
            <text
              fill="currentColor"
              fontSize={15}
              textAnchor="middle"
              x={cx(i)}
              y={BASE + 28}
            >
              {b.label}
            </text>
            {b.sublabel && (
              <text
                fill="currentColor"
                fillOpacity={0.6}
                fontSize={15}
                textAnchor="middle"
                x={cx(i)}
                y={BASE + 50}
              >
                {b.sublabel}
              </text>
            )}
          </g>
        ))}
        {arrows.map((arrow) => {
          const { angle, x1, x2, y1, y2 } = line(arrow);
          return (
            <g key={`${arrow.from}-${arrow.to}`}>
              <path
                d={`M${x1} ${y1}L${x2} ${y2}`}
                fill="none"
                markerEnd={`url(#${head})`}
                stroke="currentColor"
                strokeWidth={1.25}
              />
              {arrow.label && (
                <text
                  fill="currentColor"
                  fontSize={15}
                  textAnchor="middle"
                  transform={`translate(${(x1 + x2) / 2} ${(y1 + y2) / 2}) rotate(${angle}) translate(0 -10)`}
                >
                  {arrow.label}
                </text>
              )}
            </g>
          );
        })}
        <path
          d={`M40 ${BASE}H${W - 40}`}
          stroke="currentColor"
          strokeWidth={1.25}
        />
      </svg>
      {caption && (
        // text-ink-2, not text-muted: post bodies redefine --muted as a background color.
        <figcaption className="mt-2 text-center text-sm text-ink-2">
          {caption}
        </figcaption>
      )}
    </figure>
  );
}
