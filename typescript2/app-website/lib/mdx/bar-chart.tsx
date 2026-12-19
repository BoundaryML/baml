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
const GROUP_GAP = 8; // between the bars of a group
const PLOT_H = 200;
const TOP = 70; // room for the title and the tallest bar's value
const BASE = TOP + PLOT_H;
const H = BASE + 70;
const PURPLE = 'var(--color-clover-300, #caaaf2)';

/** Bar chart for blog posts. `unit` is appended to each value (e.g. " s");
 *  Each of `bars` is a bar or a list of bars drawn side by side as a group:
 *  a group's bars share a `label`, shown once under the group, and each bar's
 *  `sublabel` is shown under that bar.
 *  Each of `arrows` connects two bars, given by their index counting every
 *  bar in order (group members included), with an optional label.
 *  `labelSize` is the font size of the labels and sublabels under the bars
 *  (default 15); shrink it when long labels run into each other.
 *  `caption` is shown under the chart; so is any content between the tags,
 *  which MDX parses as Markdown (footnotes and links work there, not in
 *  `caption={...}`). */
export function BarChart({
  arrows = [],
  bars,
  caption,
  children,
  labelSize = 15,
  title,
  unit = '',
}: {
  arrows?: Arrow[];
  bars: (Bar | Bar[])[];
  caption?: ReactNode;
  children?: ReactNode;
  labelSize?: number;
  title: string;
  unit?: string;
}) {
  const hatch = useId();
  const head = useId();
  const groups = bars.map((b) => (Array.isArray(b) ? b : [b]));
  const slot = W / groups.length;
  const widest = Math.max(...groups.map((g) => g.length));
  // Narrow the bars only when the widest group would not fit its slot.
  const barW = Math.min(BAR_W, (slot * 0.85) / widest - GROUP_GAP);
  const groupCx = (g: number) => slot * g + slot / 2;
  const placed = groups.flatMap((g, gi) =>
    g.map((bar, j) => ({
      bar,
      x: groupCx(gi) + (j - (g.length - 1) / 2) * (barW + GROUP_GAP),
    })),
  );
  // Index of each group's first bar, for `arrows`.
  const starts = groups.map((_, gi) => groups.slice(0, gi).flat().length);
  const max = Math.max(...placed.map((p) => p.bar.value));
  const cx = (i: number) => placed[i]?.x ?? 0;
  const h = (v: number) => (v / max) * PLOT_H;
  const fmt = (v: number) => `${v.toLocaleString('en')}${unit}`;
  const top = (i: number) => BASE - h(placed[i]?.bar.value ?? 0);
  // ponytail: a straight line from beside one bar's top to above the other's;
  // fine for a few arrows, overlapping arrows would need routing.
  const line = ({ from, to }: Arrow) => {
    const dir = Math.sign(to - from);
    // Bars side by side (as in a group) leave no room beside them, so the
    // arrow runs from above one value to above the other.
    const close = Math.abs(cx(to) - cx(from)) < barW + 36;
    const x1 = cx(from) + dir * (close ? barW / 2 : barW / 2 + 16);
    const y1 = top(from) + (close ? -30 : 10);
    const x2 = cx(to) - (close ? 0 : dir * (barW / 2 + 20));
    const y2 = top(to) - 30;
    // Keep the label upright when the arrow points left.
    let angle = (Math.atan2(y2 - y1, x2 - x1) * 180) / Math.PI;
    if (Math.abs(angle) > 90) angle += 180;
    return { angle, x1, x2, y1, y2 };
  };

  return (
    <figure className="not-prose my-8">
      <svg
        aria-label={`${title}: ${placed
          .map(
            ({ bar: b }) =>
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
        {groups.map((g, gi) => {
          const first = starts[gi] ?? 0;
          const grouped = g.length > 1 && g.some((b) => b.sublabel); // sublabels under the bars, name below
          return (
            // biome-ignore lint/suspicious/noArrayIndexKey: groups have no id and never reorder
            <g key={gi}>
              {g.map((b, j) => {
                const x = cx(first + j);
                return (
                  // biome-ignore lint/suspicious/noArrayIndexKey: as above
                  <g key={j}>
                    <rect
                      fill={b.highlight ? `url(#${hatch})` : 'none'}
                      height={h(b.value)}
                      stroke={b.highlight ? PURPLE : 'currentColor'}
                      strokeWidth={b.highlight ? 1.75 : 1.25}
                      width={barW}
                      x={x - barW / 2}
                      y={BASE - h(b.value)}
                    />
                    <text
                      fill={b.highlight ? PURPLE : 'currentColor'}
                      fontSize={15}
                      textAnchor="middle"
                      x={x}
                      y={BASE - h(b.value) - 10}
                    >
                      {fmt(b.value)}
                    </text>
                    {b.sublabel && (
                      <text
                        fill="currentColor"
                        fillOpacity={0.6}
                        fontSize={labelSize}
                        textAnchor="middle"
                        x={x}
                        y={BASE + (grouped ? 28 : 50)}
                      >
                        {b.sublabel}
                      </text>
                    )}
                  </g>
                );
              })}
              <text
                fill="currentColor"
                fontSize={labelSize}
                textAnchor="middle"
                x={groupCx(gi)}
                y={BASE + (grouped ? 50 : 28)}
              >
                {g[0]?.label}
              </text>
            </g>
          );
        })}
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
          d={`M${Math.min(40, cx(0) - barW / 2 - 20)} ${BASE}H${Math.max(W - 40, cx(placed.length - 1) + barW / 2 + 20)}`}
          stroke="currentColor"
          strokeWidth={1.25}
        />
      </svg>
      {(caption || children) && (
        // text-ink-2, not text-muted: post bodies redefine --muted as a background color.
        <figcaption className="mt-2 text-center text-sm text-ink-2">
          {caption}
          {children}
        </figcaption>
      )}
    </figure>
  );
}
