import { Check, TriangleAlert, X } from 'lucide-react';

type Tone = 'good' | 'warn' | 'bad';
type Cell = { tone: Tone; text: string };
type Row = {
  label: string;
  cells: Cell[];
  /** Tints the row in light purple, for the option the post is arguing for. */
  highlight?: boolean;
};

const TONES = {
  bad: { className: 'text-rose-400 bg-rose-400/10', Icon: X },
  good: {
    className: 'text-[var(--color-clover-300)] bg-[var(--color-clover-300)]/10',
    Icon: Check,
  },
  warn: { className: 'text-amber-300 bg-amber-300/10', Icon: TriangleAlert },
} as const;

/** A table of options against criteria, each cell an icon (good / warn / bad) and a word or two. */
export function ComparisonTable({
  columns,
  rows,
}: {
  columns: string[];
  rows: Row[];
}) {
  return (
    <div className="not-prose my-8 overflow-x-auto">
      <table className="w-full border-separate border-spacing-0 text-sm">
        <thead>
          <tr>
            <th className="w-[34%]" />
            {columns.map((column) => (
              <th
                className="px-3 pb-3 text-center align-bottom text-xs font-medium uppercase tracking-wider text-ink-2"
                key={column}
                scope="col"
                style={{ width: `${66 / columns.length}%` }}
              >
                {column}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              className={
                row.highlight
                  ? '[&>*]:border-y [&>*]:border-[var(--color-clover-300)]/40 [&>*]:bg-[var(--color-clover-300)]/[0.06] [&>:first-child]:rounded-l-lg [&>:first-child]:border-l [&>:last-child]:rounded-r-lg [&>:last-child]:border-r'
                  : '[&>*]:border-t [&>*]:border-white/10'
              }
              key={row.label}
            >
              <th
                className={`px-4 py-4 text-left font-medium ${row.highlight ? 'text-[var(--color-clover-300)]' : 'text-ink'}`}
                scope="row"
              >
                {row.label}
              </th>
              {row.cells.map(({ text, tone }, i) => {
                const { className, Icon } = TONES[tone];
                return (
                  <td
                    className="px-3 py-4 text-center"
                    // biome-ignore lint/suspicious/noArrayIndexKey: cells line up with columns
                    key={i}
                  >
                    <span className="inline-flex flex-col items-center gap-1.5">
                      <span
                        className={`grid size-7 place-items-center rounded-full ${className}`}
                      >
                        <Icon
                          aria-hidden
                          className="size-4"
                          strokeWidth={2.5}
                        />
                      </span>
                      <span className="text-xs text-ink-2">{text}</span>
                    </span>
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
